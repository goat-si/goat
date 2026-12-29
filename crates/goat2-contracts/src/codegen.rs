//! Generated artifacts: TypeScript (ts-rs) and JSON Schema (schemars).
//!
//! [render_all] returns `repo-relative path -> contents` for the files this crate owns under
//! `packages/contracts-rs/`. The `generated` integration test compares them with the committed
//! files; `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` rewrites them
//! (and removes stale files inside the owned directories).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use schemars::generate::SchemaSettings;
use schemars::transform::RecursiveTransform;
use schemars::{JsonSchema, Schema};
use ts_rs::TS;

use crate::limits;
use crate::*;

/// Generated TypeScript, one file per type plus `index.ts` and `limits.ts`.
pub const TS_DIR: &str = "packages/contracts-rs/src/generated";
/// One JSON Schema per root type, `<Root>.schema.json`.
pub const SCHEMA_DIR: &str = "packages/contracts-rs/schema";
/// Directories the generator owns entirely.
pub const OWNED_DIRS: [&str; 2] = [TS_DIR, SCHEMA_DIR];

/// `repo-relative path -> contents`.
pub type Files = BTreeMap<String, String>;

/// The root types. Each gets a JSON Schema; TypeScript covers them and everything they use.
pub const ROOTS: [&str; 497] = [
    "ThreadCleanupTarget",
    "ThreadCleanupState",
    "ThreadCleanupReason",
    "ThreadCleanupFolder",
    "ThreadCleanupItem",
    "ThreadCleanupResult",
    "AutomaticUpdateWindow",
    "CloudAgentRequest",
    "CloudAgentResult",
    "IssueWriteInput",
    "IssueWriteResult",
    "PullRequestPermissionsResult",
    "PullRequestActionInput",
    "PullRequestUpdateInput",
    "PullRequestCommentInput",
    "PullRequestCommentUpdateInput",
    "PullRequestSubmitReviewInput",
    "PullRequestThreadReplyInput",
    "PullRequestThreadResolutionInput",
    "PullRequestReactionInput",
    "PullRequestFileViewedInput",
    "PullRequestReviewerCandidatesInput",
    "PullRequestAssigneeCandidatesInput",
    "PullRequestReviewerRequestInput",
    "PullRequestLabelChangeInput",
    "PullRequestAssigneeChangeInput",
    "PullRequestReviewerCandidateList",
    "PullRequestLabelCandidateList",
    "PullRequestAssigneeCandidateList",
    "PullRequestMilestoneCandidatesInput",
    "PullRequestMilestoneChangeInput",
    "PullRequestMilestoneCandidateList",
    "OwnerProfile",
    "AccountState",
    "EntitlementSnapshot",
    "EarlyAccessState",
    "EarlyAccessRedeemRequest",
    "EarlyAccessRedeemResult",
    "ConnectStatus",
    "ConnectInvite",
    "WorktreeInventory",
    "WorktreeInventoryRow",
    "WorktreeInventoryThread",
    "WorktreeInventoryCleanup",
    "WorktreeSnapshotRow",
    "WorktreeRemoval",
    "MeshCache",
    "StorageCleanupSettings",
    "StorageCleanupReport",
    "StorageCleanupRun",
    "ThreadWorkspaceStatus",
    "ThreadWorkspaceRestoreResult",
    "WorktreeCleanupPreview",
    "WorktreeSnapshot",
    "ThreadWorkspaceRestoreFailure",
    "WorktreeCleanup",
    "WorktreeCleanupRules",
    "WorktreeCleanupPatch",
    "StorageCleanupSettingsPatch",
    "StorageCleanupReportEntry",
    "PhoneRow",
    "PhoneInvite",
    "PhoneTrustLevel",
    "TemporaryWebSessionRow",
    "TemporaryWebSessionAlert",
    "AttachmentUploadRequest",
    "AttachmentUploadUrl",
    "ComputerUsePermissions",
    "MeshCacheEntry",
    "ThreadStartMcpInput",
    "ThreadStartMcpResult",
    "ThreadLaunchMcpInput",
    "ThreadLaunchMcpResult",
    "ThreadListMcpInput",
    "ThreadReplyWait",
    "ThreadReplyOutcome",
    "ThreadRepliesSnapshot",
    "ThreadRepliesInbox",
    "ExternalJob",
    "ExternalJobListPage",
    "ExternalJobDetail",
    "ExternalJobActionResult",
    "OriginClient",
    "ThreadGroup",
    "ThreadGroupCreateInput",
    "ThreadGroupListInput",
    "ThreadGroupReadInput",
    "ThreadGroupUpdateInput",
    "ThreadGroupDeleteInput",
    "ThreadGroupDeleteResult",
    "ThreadGroupListResult",
    "ThreadGroupSpawnInput",
    "ThreadGroupSpawnResult",
    "ThreadForceStopInput",
    "ThreadForceStopResult",
    "ReviewFindingsRecordMcpInput",
    "ReviewFindingsRecordMcpResult",
    "PullRequestActionMcpInput",
    "PullRequestActionMcpResult",
    "PullRequestCreateMcpInput",
    "PullRequestCreateMcpResult",
    "MachineRef",
    "MachineDecommissionRecord",
    "MachineDecommissionOptions",
    "MachineStatus",
    "HostSample",
    "FleetMachineWork",
    "FleetAgentWork",
    "FleetMachine",
    "FleetSnapshot",
    "HostAgentLoad",
    "HostOffloadDecision",
    "HostOffloadRecommendation",
    "ThreadOffloadPhase",
    "ThreadOffloadResult",
    "FleetRelayUsage",
    "FleetAlert",
    "FleetSummary",
    "FleetMachineSummary",
    "MeshHello",
    "PeerFrame",
    "HostJsonFile",
    "ServerOwnerLogLine",
    "HostEngineGroup",
    "DirectRoute",
    "AgentCursorSnapshot",
    "BotProfile",
    "BotProposal",
    "CardFile",
    "ChannelAttentionEvent",
    "ClientFrame",
    "DecisionAnswerInput",
    "DecisionEscalateInput",
    "DecisionItem",
    "DecisionRequestInput",
    "DeviceSettings",
    "DiffScope",
    "EngineDiagnosis",
    "Fold",
    "GoatProjectFile",
    "HostFrame",
    "HostPressureReason",
    "ProviderRouteHealth",
    "HostPressure",
    "HostDiskPressure",
    "HostAdmission",
    "HostSettingsFile",
    "LogEvent",
    "LogHeader",
    "LogLine",
    "McpAppRequestErrorReason",
    "Project",
    "ProjectCloneInput",
    "ProjectCloneResult",
    "ProjectCloneSnapshot",
    "ProjectCloneStarted",
    "ProjectCloneActionResult",
    "ProjectCreateInput",
    "ProjectCreateResult",
    "ProjectDeleteInput",
    "ProjectOpened",
    "ProjectListInput",
    "ProjectListResult",
    "ProjectReadInput",
    "ProjectReadResult",
    "ProjectUpdateInput",
    "ProjectSearchEntriesInput",
    "ProjectSearchEntriesResult",
    "ProjectSearchContentsInput",
    "ProjectSearchContentsResult",
    "ProjectEntriesFailure",
    "ProjectsFile",
    "ProviderCapabilities",
    "ProviderProbeResult",
    "ProviderUsageSnapshot",
    "UsageLedgerSnapshot",
    "PullRequestDetailTab",
    "PullRequestListState",
    "PullRequestInvolvement",
    "PullRequestListCursor",
    "PullRequestListResult",
    "PullRequestSummary",
    "PullRequestRef",
    "PullRequestDetail",
    "IssueDetail",
    "IssueCommentPage",
    "IssueSearchPage",
    "IssueListItem",
    "RequiredCheckPolicyState",
    "RequiredCheckContext",
    "RequiredCheckApp",
    "RequiredCheckPolicy",
    "PullRequestMergeQueueRemoval",
    "PullRequestMergeQueue",
    "PullRequestClosingIssue",
    "PullRequestClosingIssues",
    "PullRequestCheck",
    "PullRequestReactionContent",
    "PullRequestCommentKind",
    "PullRequestDiffSide",
    "PullRequestChangeType",
    "PullRequestReaction",
    "PullRequestComment",
    "PullRequestThreadComment",
    "PullRequestReviewThread",
    "PullRequestOverviewThread",
    "PullRequestCommit",
    "PullRequestActivity",
    "PullRequestDiffRevision",
    "PullRequestReadArgs",
    "PullRequestDiffArgs",
    "GitPreparePullRequestThreadArgs",
    "PullRequestOmittedFileStat",
    "PullRequestDiffResult",
    "PullRequestDiffFileContentsArgs",
    "PullRequestDiffFileContentsResult",
    "PullRequestLinkedThread",
    "PullRequestLinkedThreads",
    "MergeCapabilities",
    "ForgeProviderStatus",
    "ProviderAuth",
    "ProviderAccount",
    "RequestSecretInput",
    "RequestSecretResult",
    "RightPanelKind",
    "HostCursorFrame",
    "ScreenRunRequest",
    "ScreenRunResult",
    "SecretRequest",
    "SecretEnvelopeMeta",
    "SecretIntakeOffer",
    "SealedSecretEnvelope",
    "SecretReceiptOutcome",
    "SecretReceipt",
    "SecretRouteTrustKind",
    "SecretRouteTrust",
    "VaultSkipReason",
    "VaultChoiceSummary",
    "SecretIntakeReply",
    "RemoteVaultItemKind",
    "RemoteVaultItem",
    "RemoteVaultReply",
    "RemoteVaultAction",
    "MachineCheckRequest",
    "MachineCheckReply",
    "OnePasswordAccount",
    "SecretProviderTestResult",
    "SecretProviderUseKind",
    "SecretProviderUse",
    "SecretProvidersRequest",
    "SecretProvidersReply",
    "ProjectServerRef",
    "SecretRequestAnswerInput",
    "SecretRequestFailureReason",
    "ServerProviderEntry",
    "ThreadCard",
    "TurnItem",
    "TurnItemBody",
    "WorktreesDirectoryStatus",
    "WorktreeMcpHandoffInput",
    "WorktreeMcpHandoffResult",
    "WorktreeMcpSetupScriptStatus",
    "WorktreeMcpContinuationStatus",
    "WorktreeMcpStatusResult",
    "WorktreeMcpFailure",
    "WorktreeMcpBoundThread",
    "WorktreeMcpInventoryEntry",
    "WorktreeMcpInventoryInput",
    "WorktreeMcpInventoryResult",
    "WorktreeMcpRemoveInput",
    "WorktreeMcpRemoveResult",
    "WorktreeMcpCleanupInput",
    "WorktreeMcpCleanupEntry",
    "WorktreeMcpCleanupResult",
    "ThreadOrganizeInput",
    "ThreadOrganizeResult",
    "OrchestratorMcpThreadSearchInput",
    "OrchestratorMcpThreadSearchMatch",
    "OrchestratorMcpThreadSearchResult",
    "GlobalSkillsInventory",
    "DesktopAppsListing",
    "McpServerConfig",
    "McpServerInput",
    "McpOAuthStatusResponse",
    "McpOAuthLoginRequest",
    "McpOAuthLoginResponse",
    "McpOAuthRevokeRequest",
    "McpOAuthErrorBody",
    "MemoryFileEntry",
    "MemoryFileDocument",
    "MemorySearchResult",
    "MemoryEditResult",
    "MemoryRememberResult",
    "MemoryForgetResult",
    "BotMemoryResetResult",
    "SessionClearReason",
    "SessionCleared",
    "SessionClearedResult",
    "BranchExecutionMode",
    "PendingBranchCarryover",
    "BranchFoldState",
    "BranchSwitched",
    "BranchSwitchedResult",
    "MemorySourceResult",
    "MemoryBudgetSnapshot",
    "MemoryStatusSnapshot",
    "MemoryCompactResult",
    "MemoryRebuildIndexResult",
    "MemorySyncFrame",
    "MemorySyncOp",
    "MemorySyncStatusSnapshot",
    "CssSanitizerRejection",
    "ClientAppearanceSettingsFile",
    "KeybindingsFile",
    "AppearanceThemeReadResult",
    "AppearanceThemeSetInput",
    "AppearanceThemeSetResult",
    "ThemeBackgroundUploadResult",
    "ThemeBackgroundDeleteResult",
    "ThemeImportResult",
    "OpenVsxSearchResult",
    "OpenVsxImportResult",
    "MachineColorSetInput",
    "MachineColorSetResult",
    "ReplyAddress",
    "SlackAuthMode",
    "SlackBotBinding",
    "SlackChannelScope",
    "SlackConnectionConfig",
    "SlackConnectionStatus",
    "SlackDeliveryError",
    "SlackLeaseState",
    "SlackOutboxEntry",
    "SlackOutboxStatus",
    "SlackToolOptIns",
    "ChannelPlatform",
    "ChannelConnectionMode",
    "ChannelConnectionStatus",
    "ChannelAuthMode",
    "ChannelScope",
    "ChannelBotBinding",
    "ChannelAttachmentCapability",
    "ChannelConnectionConfig",
    "ChannelCredentialsInput",
    "ChannelLinkedUserView",
    "ChannelLinkCodeView",
    "ChannelScopeOption",
    "ChannelPingView",
    "ChannelOAuthStartResult",
    "ChannelOAuthCompleteInput",
    "BotChannelOp",
    "BotChannelResult",
    "BotApiOp",
    "BotApiResult",
    "BotApiPostRequest",
    "BotApiMessageResponse",
    "GuestShareRecord",
    "GuestShareCreateInput",
    "GuestShareSnapshotView",
    "WebhookIngressConfig",
    "WebhookIngressDecision",
    "MemoryDreamReport",
    "MemoryDreamPendingApproval",
    "TurnMemoryReceipt",
    "BotNoteSearchResult",
    "CodeRunRequest",
    "CodeRunLimitsInput",
    "ProviderCodeMode",
    "CodeCellApprovalMeta",
    "SidecarSlotState",
    "SidecarBackpressurePolicy",
    "SidecarSlotSummary",
    "SidecarEventEnvelope",
    "SidecarOutboundMessage",
    "SidecarHealthPayload",
    "DevImportStatus",
    "DevImportSectionStatus",
    "DevImportReport",
    "Goat1ImportProblem",
    "Goat1ImportReport",
    "CodexCatalogCursor",
    "CodexCatalogProject",
    "CodexCatalogThread",
    "CodexCatalogLeftOut",
    "CodexCatalog",
    "CodexImportProblemReason",
    "CodexImportProblem",
    "CodexImportReport",
    "GitPullRequest",
    "GitPullResult",
    "ThreadCardPullRequest",
    "ProactiveBotSettings",
    "ProactiveAction",
    "ProactiveActionResult",
    "ProactiveStatusSnapshot",
    "ProactiveBriefing",
    "ProactiveDraft",
    "ProactiveAuditEntry",
    "LiveVoiceSessionStartRequest",
    "LiveVoiceSessionStartResponse",
    "LiveVoiceBargeInRequest",
    "LiveVoiceBargeInResponse",
    "LiveVoiceCapabilitiesSnapshot",
    "LiveVoiceServerEvent",
    "LiveVoiceProviderStatus",
    "LiveVoiceSettings",
    "LiveVoiceByokConfigSnapshot",
    "LiveVoiceKeySetRequest",
    "LiveVoiceTtsRequest",
    "LiveV2Capabilities",
    "LiveV2Start",
    "LiveV2Started",
    "LiveV2ClientFrame",
    "LiveV2ServerFrame",
    "DictationStealthHandoffResult",
    "SkillModificationProposal",
    "SkillApprovalReply",
    "SkillApprovalTombstone",
    "SkillApprovalCommitOutcome",
    "GenUiCardSpec",
    "GenUiNode",
    "GenUiStateBinding",
    "GenUiIntent",
    "CodexHooksRequest",
    "CodexHooksResult",
    "ConnectorManifestRecord",
    "BotConnectorBindings",
    "StandingGrantRecord",
    "StarterCatalogEntry",
    "GoogleDisconnectPreview",
    "GoogleDisconnectPreviewRequest",
    "GoogleDisconnectPurgeRequest",
    "GoogleDisconnectResult",
    "ConnectorFailureHint",
    "ConnectorApprovalPreview",
    "ConnectorsSnapshot",
    "ControlApprovalsSnapshot",
    "ControlLeaseRevokeRequest",
    "ControlUndoRequest",
    "ConnectorApprovalDecisionRequest",
    "ConnectorToolTierUpdateRequest",
    "ConnectorDefaultWriteTierRequest",
    "GoogleAiTransferPolicyState",
    "GoogleAiTransferConsentRequest",
    "GoogleAiTransferPaidKeyRequest",
    "GoogleWorkspaceMarks",
    "GoogleWorkspaceMarkReview",
    "GoogleWorkspaceMarkReviewRequest",
    "BotReadOnlyAllowRecord",
    "ApprovalOrigin",
    "BoardEvent",
    "BoardMembership",
    "BoardPlan",
    "BoardSummary",
    "BoardUpdate",
    "BoardWsAction",
    "BoardErrorBody",
    "BoardReadInput",
    "BoardReadResult",
    "BoardMemberStatus",
    "BoardWaitScope",
    "BoardChannelOp",
    "BoardChannel",
    "BoardChannelInput",
    "BoardChannelResult",
    "BoardRosterEntry",
    "BoardPostInput",
    "BoardPostResult",
    "BoardWaitInput",
    "BoardWaitResult",
    "BoardAckInput",
    "BoardAckResult",
    "BoardMembersInput",
    "BoardMembersResult",
    "BoardJoinInput",
    "BoardJoinResult",
    "BoardLeaveInput",
    "BoardLeaveResult",
    "BoardPlanReadInput",
    "BoardPlanReadResult",
    "BoardPlanUpdateInput",
    "BoardPlanUpdateResult",
    "BoardWsActionResult",
    "BoardSubscription",
    "BoardThreadBoard",
    "BoardThreadBoards",
    "BotRoom",
    "BotRooms",
    "BoardStallClass",
    "BoardStallStatus",
    "BoardStatusMember",
    "BoardStatusResult",
    "BoardWakeInput",
    "BoardWakeResult",
    "BotWaitsSnapshot",
    "BotWaitCancelResult",
    "TeamRoutinesListResult",
];

const HEADER: &str =
    "// Generated by goat2-contracts (crates/goat2-contracts/src/codegen.rs). Do not edit.\n";

/// ts-rs settings: `number` for u64 (see [limits::MAX_SAFE_WIRE_INTEGER]), `.ts` import
/// extensions for NodeNext.
pub fn ts_config(out_dir: &Path) -> ts_rs::Config {
    ts_rs::Config::new()
        .with_large_int("number")
        .with_import_extension(Some("ts"))
        .with_out_dir(out_dir)
}

fn unique_temp_dir(kind: &str) -> Result<PathBuf, String> {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let dir = std::env::temp_dir().join(format!(
        "goat2-contracts-{kind}-{}-{}-{nanos}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    // The goat2 command exports into the shared temp folder: a name someone else already took fails.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(&dir)
        .map_err(|e| format!("create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Read every file under `dir` into `out`, keyed by `/`-separated path relative to `base`.
pub fn read_tree(base: &Path, dir: &Path, out: &mut Files) -> Result<(), String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("read {}: {e}", dir.display())),
    };
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            read_tree(base, &path, out)?;
        } else {
            let rel = path
                .strip_prefix(base)
                .map_err(|e| e.to_string())?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            out.insert(rel, text);
        }
    }
    Ok(())
}

fn export<T: TS + 'static>(cfg: &ts_rs::Config) -> Result<(), String> {
    T::export_all(cfg).map_err(|e| format!("ts-rs export {}: {e}", std::any::type_name::<T>()))
}

fn export_one<T: TS + 'static>(cfg: &ts_rs::Config) -> Result<(), String> {
    T::export(cfg).map_err(|e| format!("ts-rs export {}: {e}", std::any::type_name::<T>()))
}

mod fixtures;
mod schemas;
mod typescript;

pub use fixtures::{FIXTURE_TS, Fixture, load_fixtures, render_fixture_module};
pub use schemas::{render_json_schemas, schema_value};
pub use typescript::render_typescript;

/// `limits.ts`: the Rust constants and the log event type list.
pub fn render_limits() -> String {
    let mut out = String::from(HEADER);
    macro_rules! constant {
        ($($name:ident),* $(,)?) => {
            $(if stringify!($name) == "MAX_CONCURRENT_RUNS" {
                out.push_str("/** Upper bound for GOAT2_MAX_RUNS; the host default has no fixed run cap. */\n");
            }
            out.push_str(&format!("export const {} = {};\n", stringify!($name), limits::$name));)*
        };
    }
    constant!(
        BOT_INSTRUCTIONS_MAX_CHARS,
        BOT_INSTRUCTIONS_MAX_BYTES,
        BOT_APPROVED_FALLBACKS_MAX,
        REQUEST_CONTEXT_MAX_CHARS,
        MARK_READ_MANY_MAX,
        LOG_FORMAT_VERSION,
        CARD_FILE_FORMAT_VERSION,
        CARD_FILE_PENDING_HANDOFF_VERSION,
        CARD_FILE_GOAL_VERSION,
        HOST_FRAME_MAX_BYTES,
        SUBAGENT_ACTIVITY_MAX_STEPS,
        SUBAGENT_STEP_TEXT_MAX_UTF16,
        SUBAGENT_ACTIVITY_MAX_BYTES,
        WORKTREE_INVENTORY_MAX_BYTES,
        MAX_SAFE_WIRE_INTEGER,
        CARD_TITLE_MAX_CHARS,
        NEEDS_YOU_SUMMARY_MAX_CHARS,
        CARD_EXCERPT_MAX_CHARS,
        LATEST_RUN_REASON_MAX_CHARS,
        CARD_PULL_REQUESTS_MAX,
        CHILD_SUMMARY_MAX_BYTES,
        BLOB_THRESHOLD_BYTES,
        MAX_CONCURRENT_RUNS,
        MAX_CONCURRENT_STARTS,
        MAX_CHILD_DEPTH,
        ENGINE_IDLE_STOP_SECS,
        COLLECT_WINDOW_MS,
        CHILD_WAKE_COALESCE_MS,
        REPLAY_MAX_EVENTS,
        REPLAY_MAX_BYTES,
        COMPACT_REPLAY_MAX_TURNS,
        COMPACT_REPLAY_MAX_BYTES,
        REPLAY_BATCH_MAX_EVENTS,
        REPLAY_BATCH_MAX_BYTES,
        CLIENT_FRAME_ID_MAX_UTF16,
        COMMAND_OUTPUT_TAIL_UTF16,
        COMMAND_OUTPUT_LIVE_MAX,
        COMMAND_OUTPUT_BEHIND_UTF16,
        INBOX_PART_MAX_BYTES,
        INBOX_UNREADABLE_IDS_MAX,
        MAX_SNOOZE_PRESETS,
        MAX_SNOOZE_PRESET_MINUTES,
        DEFAULT_WORKTREE_KEEP_RECENT,
        DEFAULT_WORKTREE_AFTER_DAYS,
        DEFAULT_WORKTREE_SNAPSHOT_DAYS,
        DEFAULT_WORKTREE_BUILD_OUTPUT_HOURS,
        DEFAULT_WORKTREE_BUILD_OUTPUT_BUDGET_GIB,
        INBOX_SNAPSHOT_ID_MAX_CHARS,
        PING_INTERVAL_SECS,
        MESH_HELLO_WAIT_SECS,
        AGENT_NICE,
        ENGINE_GROUP_MEMORY_LIMIT_BYTES,
        ENGINE_MEMORY_SAMPLE_SECS,
        ENGINE_MEMORY_WARN_PERCENT,
        WORKSPACE_FILE_PATH_MAX_UTF16,
        WORKSPACE_FILE_CONTENTS_MAX_BYTES,
        WORKSPACE_FILE_VERSION_MAX_BYTES,
        PROVIDER_SWITCHED_LINE_VERSION,
        GOAL_LINE_VERSION,
        SESSION_CLEARED_LINE_VERSION,
        BRANCH_LINE_VERSION,
        CARD_FILE_BRANCH_VERSION,
        BROWSE_PATH_MAX_UTF16,
        BROWSE_ENTRIES_MAX,
        WORKSPACE_GIT_STATUS_MAX_ENTRIES,
        WORKSPACE_GIT_STATUS_MAX_PATH_BYTES,
        WORKSPACE_SEARCH_RESULT_MAX_BYTES,
        ATTACHMENT_UPLOAD_URL_TTL_MS,
        PENDING_ATTACHMENT_MAX_AGE_MS,
        ATTACHMENT_IMAGE_MAX_BYTES,
        ATTACHMENT_FILE_MAX_BYTES,
        ATTACHMENT_NAME_MAX_CHARS,
        ATTACHMENT_FILE_MIME_TYPE_MAX_CHARS,
        ATTACHMENTS_PER_INPUT_MAX,
        ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX,
        MEMORY_L1_FILE_MAX_BYTES,
        MEMORY_PAGE_MAX_BYTES,
        MEMORY_EPISODIC_SHARD_MAX_BYTES,
        MEMORY_HISTORY_MAX_VERSIONS,
        MEMORY_HISTORY_MAX_BYTES_PER_FILE,
        MEMORY_FILES_TARGET_BYTES,
        MEMORY_FILES_HARD_BYTES,
        MEMORY_SHRINK_GATE_MIN_BYTES,
        MEMORY_SHRINK_GATE_MAX_DROP_PERCENT,
        MEMORY_INJECT_L1_MAX_LINES,
        MEMORY_INJECT_L1_MAX_CHARS,
        MEMORY_SYNC_JOURNAL_TARGET_BYTES,
        MEMORY_SYNC_JOURNAL_HARD_BYTES,
        MEMORY_SYNC_INBOX_MAX_OPS,
        MEMORY_SYNC_INBOX_MAX_BYTES,
        MEMORY_SYNC_INBOX_MAX_PER_ORIGIN,
        MEMORY_SYNC_INBOX_TTL_SECS,
        MEMORY_SYNC_PEER_LIVE_WINDOW_SECS,
        MEMORY_SYNC_GC_BATCH_ROWS,
        MEMORY_SYNC_VACUUM_PAGES,
        MEMORY_SYNC_SNAPSHOT_MAX_BYTES,
        MEMORY_SEARCH_DEFAULT_LIMIT,
        MEMORY_SEARCH_MAX_LIMIT,
        MEMORY_STATUS_DEBOUNCE_MS,
        MEMORY_USER_L1_MAX_CHARS,
        MEMORY_RULES_L1_MAX_CHARS,
        MEMORY_BOT_L1_MAX_CHARS,
        MEMORY_RECALL_MAX_HITS,
        MEMORY_RECALL_MAX_CHARS,
        MEMORY_HISTORY_GLOBAL_MAX_BYTES,
        PREVIEW_FRAME_MIN_WIDTH,
        PREVIEW_FRAME_MAX_WIDTH,
        PREVIEW_FRAME_BROWSER_MAX_WIDTH,
        PREVIEW_FRAME_MIN_INTERVAL_MS,
        PREVIEW_FRAME_BROWSER_MIN_INTERVAL_MS,
        PREVIEW_FRAME_MAX_BYTES,
        PREVIEW_FRAME_STALE_MS,
        WIDGET_STREAM_MAX_BYTES,
        WIDGET_STATE_MAX_BYTES,
    );
    let tags = LogEvent::TYPE_TAGS
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(", ");
    out.push_str(&format!(
        "export const LOG_EVENT_TYPES = [{tags}] as const;\n"
    ));
    out
}

/// Bound every `uint64` to `maximum: 2^53-1` and every `int64` to `+/-(2^53-1)`, matching serde_util.
/// A tighter bound a type declares (`#[schemars(range(..))]`) is kept.
fn sorted(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut entries: Vec<_> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            serde_json::Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(sorted).collect())
        }
        other => other,
    }
}

/// The JSON Schema (draft 2020-12, deserialize contract: what readers accept) for one type.
/// Everything the generator owns.
pub fn render_all() -> Result<Files, String> {
    let mut files = render_typescript()?;
    files.extend(render_json_schemas());
    let mut fixture_module = render_fixture_module(&load_fixtures()?);
    // Fork boundary cases are raw data: invalid inputs cannot satisfy the generated wire types.
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut boundary = Files::new();
    for dir in ["normalize", "invalid/client_frame", "invalid/log_line"] {
        read_tree(&base, &base.join(dir), &mut boundary)?;
    }
    for (path, text) in boundary {
        let name = path.rsplit('/').next().ok_or("invalid fixture path")?;
        if !name.starts_with("fork_") {
            continue;
        }
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
        let identifier = path
            .strip_suffix(".json")
            .ok_or("invalid fixture path")?
            .replace('/', "__");
        fixture_module.push_str(&format!(
            "export const {identifier} = {} as const;\n\n",
            serde_json::to_string_pretty(&sorted(value))
                .map_err(|error| format!("serialize fixture {path}: {error}"))?
        ));
    }
    files.insert(FIXTURE_TS.into(), fixture_module);
    Ok(files)
}
