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
pub const ROOTS: [&str; 295] = [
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
    "AttachmentUploadRequest",
    "AttachmentUploadUrl",
    "ComputerUsePermissions",
    "MeshCacheEntry",
    "ThreadStartMcpInput",
    "ThreadStartMcpResult",
    "ThreadLaunchMcpInput",
    "ThreadLaunchMcpResult",
    "ThreadReplyWait",
    "ThreadReplyOutcome",
    "ThreadRepliesSnapshot",
    "ThreadRepliesInbox",
    "ReviewFindingsRecordMcpInput",
    "ReviewFindingsRecordMcpResult",
    "PullRequestActionMcpInput",
    "PullRequestActionMcpResult",
    "MachineRef",
    "MachineDecommissionRecord",
    "MachineDecommissionOptions",
    "MachineStatus",
    "HostSample",
    "FleetMachineWork",
    "FleetAgentWork",
    "FleetMachine",
    "FleetSnapshot",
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
    "ScreenRunRequest",
    "ScreenRunResult",
    "SecretRequest",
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
    "GitPullRequest",
    "GitPullResult",
    "ThreadCardPullRequest",
    "MediaGenerateImageArgs",
    "MediaEditImageArgs",
    "MediaGenerateVideoArgs",
    "MediaGenerationResult",
    "MediaModelCapability",
    "MediaCapabilitiesResponse",
    "MediaSaveOutputArgs",
    "MediaSaveOutputResult",
    "MediaVideoKeyframe",
    "CompactMediaGenRef",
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
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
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

/// TypeScript for every root and its dependencies, plus `index.ts` and `limits.ts`.
pub fn render_typescript() -> Result<Files, String> {
    let dir = unique_temp_dir("ts")?;
    let cfg = ts_config(&dir);
    let result = (|| {
        export::<MemberRole>(&cfg)?;
        export::<ArtifactRecord>(&cfg)?;
        export::<ArtifactVersionRecord>(&cfg)?;
        export::<ArtifactReference>(&cfg)?;
        export::<ArtifactErrorCode>(&cfg)?;
        export::<MeshCache>(&cfg)?;
        export::<StorageCleanupSettings>(&cfg)?;
        export::<StorageCleanupReport>(&cfg)?;
        export::<StorageCleanupRun>(&cfg)?;
        export::<ThreadWorkspaceStatus>(&cfg)?;
        export::<ThreadWorkspaceRestoreResult>(&cfg)?;
        export::<WorktreeCleanupPreview>(&cfg)?;
        export::<WorktreeSnapshot>(&cfg)?;
        export::<WorktreeInventory>(&cfg)?;
        export::<WorktreeInventoryRow>(&cfg)?;
        export::<WorktreeInventoryThread>(&cfg)?;
        export::<WorktreeInventoryCleanup>(&cfg)?;
        export::<WorktreeSnapshotRow>(&cfg)?;
        export::<WorktreeRemoval>(&cfg)?;
        export::<ThreadWorkspaceRestoreFailure>(&cfg)?;
        export::<WorktreeCleanup>(&cfg)?;
        export::<WorktreeCleanupRules>(&cfg)?;
        export::<WorktreeCleanupPatch>(&cfg)?;
        export::<StorageCleanupSettingsPatch>(&cfg)?;
        export::<StorageCleanupReportEntry>(&cfg)?;
        export::<PhoneRow>(&cfg)?;
        export::<PhoneInvite>(&cfg)?;
        export::<PhoneTrustLevel>(&cfg)?;
        export::<AttachmentImageMimeType>(&cfg)?;
        export::<AttachmentUploadRequest>(&cfg)?;
        export::<AttachmentUploadUrl>(&cfg)?;
        export::<ComputerUsePermissions>(&cfg)?;
        export::<MeshCacheEntry>(&cfg)?;
        export::<ThreadStartMcpInput>(&cfg)?;
        export::<ThreadStartMcpResult>(&cfg)?;
        export::<ThreadLaunchMcpInput>(&cfg)?;
        export::<ThreadLaunchMcpResult>(&cfg)?;
        export::<ThreadReplyWait>(&cfg)?;
        export::<ThreadReplyOutcome>(&cfg)?;
        export::<ThreadRepliesSnapshot>(&cfg)?;
        export::<ThreadRepliesInbox>(&cfg)?;
        export::<ReviewFindingsRecordMcpInput>(&cfg)?;
        export::<ReviewFindingsRecordMcpResult>(&cfg)?;
        export::<PullRequestActionMcpInput>(&cfg)?;
        export::<PullRequestActionMcpResult>(&cfg)?;
        export::<MachineRef>(&cfg)?;
        export::<MachineDecommissionRecord>(&cfg)?;
        export::<MachineDecommissionOptions>(&cfg)?;
        export::<MachineStatus>(&cfg)?;
        export::<HostSample>(&cfg)?;
        export::<FleetMachineWork>(&cfg)?;
        export::<FleetAgentWork>(&cfg)?;
        export::<ThreadCounters>(&cfg)?;
        export::<FleetMachine>(&cfg)?;
        export::<FleetSnapshot>(&cfg)?;
        export::<FleetRelayUsage>(&cfg)?;
        export::<FleetAlert>(&cfg)?;
        export::<FleetSummary>(&cfg)?;
        export::<FleetMachineSummary>(&cfg)?;
        export::<MeshHello>(&cfg)?;
        export::<PeerFrame>(&cfg)?;
        export::<HostJsonFile>(&cfg)?;
        export::<ServerOwnerLogLine>(&cfg)?;
        export::<HostEngineGroup>(&cfg)?;
        export::<DirectRoute>(&cfg)?;
        export::<BotProfile>(&cfg)?;
        export::<BotProposal>(&cfg)?;
        export::<CardFile>(&cfg)?;
        export::<ChannelAttentionEvent>(&cfg)?;
        export::<DecisionAnswerInput>(&cfg)?;
        export::<DecisionEscalateInput>(&cfg)?;
        export::<DecisionItem>(&cfg)?;
        export::<DecisionRequestInput>(&cfg)?;
        export::<DeviceSettings>(&cfg)?;
        export::<PhoneRelayFrame>(&cfg)?;
        export::<ProviderProbeResult>(&cfg)?;
        export::<ServerProviderEntry>(&cfg)?;
        export::<ClientFrame>(&cfg)?;
        export::<Fold>(&cfg)?;
        export::<GoatProjectFile>(&cfg)?;
        export::<HostSettingsFile>(&cfg)?;
        export::<ProjectSearchEntriesInput>(&cfg)?;
        export::<ProjectSearchEntriesResult>(&cfg)?;
        export::<ProjectSearchContentsInput>(&cfg)?;
        export::<ProjectSearchContentsResult>(&cfg)?;
        export::<ProjectEntriesFailure>(&cfg)?;
        export::<ProjectsFile>(&cfg)?;
        export::<Project>(&cfg)?;
        export::<ProjectCloneInput>(&cfg)?;
        export::<ProjectCloneResult>(&cfg)?;
        export::<ProjectCloneSnapshot>(&cfg)?;
        export::<ProjectCloneStarted>(&cfg)?;
        export::<ProjectCloneActionResult>(&cfg)?;
        export::<ProjectCreateInput>(&cfg)?;
        export::<ProjectCreateResult>(&cfg)?;
        export::<ProjectDeleteInput>(&cfg)?;
        export::<ProjectOpened>(&cfg)?;
        export::<ProjectListInput>(&cfg)?;
        export::<ProjectListResult>(&cfg)?;
        export::<ProjectReadInput>(&cfg)?;
        export::<ProjectReadResult>(&cfg)?;
        export::<ProjectUpdateInput>(&cfg)?;
        export::<HostFrame>(&cfg)?;
        export::<HostPressureReason>(&cfg)?;
        export::<ProviderRouteHealth>(&cfg)?;
        export::<HostPressure>(&cfg)?;
        export::<HostDiskPressure>(&cfg)?;
        export::<HostAdmission>(&cfg)?;
        export::<LogEvent>(&cfg)?;
        export::<LogHeader>(&cfg)?;
        export::<LogLine>(&cfg)?;
        export::<ProviderCapabilities>(&cfg)?;
        export::<ThreadCard>(&cfg)?;
        export::<TurnItem>(&cfg)?;
        export::<TurnItemBody>(&cfg)?;
        export::<AgentCursorSnapshot>(&cfg)?;
        export::<DiffScope>(&cfg)?;
        export::<CheckpointRestoreSafety>(&cfg)?;
        export::<EngineDiagnosis>(&cfg)?;
        export::<ProviderUsageSnapshot>(&cfg)?;
        export::<UsageLedgerSnapshot>(&cfg)?;
        export::<PullRequestDetailTab>(&cfg)?;
        export::<PullRequestListState>(&cfg)?;
        export::<PullRequestInvolvement>(&cfg)?;
        export::<PullRequestListCursor>(&cfg)?;
        export::<PullRequestListResult>(&cfg)?;
        export::<PullRequestSummary>(&cfg)?;
        export::<PullRequestRef>(&cfg)?;
        export::<PullRequestDetail>(&cfg)?;
        export::<IssueDetail>(&cfg)?;
        export::<IssueCommentPage>(&cfg)?;
        export::<IssueSearchPage>(&cfg)?;
        export::<IssueListItem>(&cfg)?;
        export::<RequiredCheckPolicyState>(&cfg)?;
        export::<RequiredCheckContext>(&cfg)?;
        export::<RequiredCheckApp>(&cfg)?;
        export::<RequiredCheckPolicy>(&cfg)?;
        export::<PullRequestMergeQueueRemoval>(&cfg)?;
        export::<PullRequestMergeQueue>(&cfg)?;
        export::<PullRequestClosingIssue>(&cfg)?;
        export::<PullRequestClosingIssues>(&cfg)?;
        export::<PullRequestPermissionsResult>(&cfg)?;
        export::<IssueWriteInput>(&cfg)?;
        export::<IssueWriteResult>(&cfg)?;
        export::<PullRequestActionInput>(&cfg)?;
        export::<PullRequestUpdateInput>(&cfg)?;
        export::<PullRequestCommentInput>(&cfg)?;
        export::<PullRequestCommentUpdateInput>(&cfg)?;
        export::<PullRequestSubmitReviewInput>(&cfg)?;
        export::<PullRequestThreadReplyInput>(&cfg)?;
        export::<PullRequestThreadResolutionInput>(&cfg)?;
        export::<PullRequestReactionInput>(&cfg)?;
        export::<PullRequestFileViewedInput>(&cfg)?;
        export::<PullRequestReviewerCandidatesInput>(&cfg)?;
        export::<PullRequestAssigneeCandidatesInput>(&cfg)?;
        export::<PullRequestReviewerRequestInput>(&cfg)?;
        export::<PullRequestLabelChangeInput>(&cfg)?;
        export::<PullRequestAssigneeChangeInput>(&cfg)?;
        export::<PullRequestReviewerCandidateList>(&cfg)?;
        export::<PullRequestLabelCandidateList>(&cfg)?;
        export::<PullRequestAssigneeCandidateList>(&cfg)?;
        export::<PullRequestMilestoneCandidatesInput>(&cfg)?;
        export::<PullRequestMilestoneChangeInput>(&cfg)?;
        export::<PullRequestMilestoneCandidateList>(&cfg)?;
        export::<PullRequestCheck>(&cfg)?;
        export::<PullRequestReactionContent>(&cfg)?;
        export::<PullRequestCommentKind>(&cfg)?;
        export::<PullRequestDiffSide>(&cfg)?;
        export::<PullRequestChangeType>(&cfg)?;
        export::<PullRequestReaction>(&cfg)?;
        export::<PullRequestComment>(&cfg)?;
        export::<PullRequestThreadComment>(&cfg)?;
        export::<PullRequestReviewThread>(&cfg)?;
        export::<PullRequestOverviewThread>(&cfg)?;
        export::<PullRequestCommit>(&cfg)?;
        export::<PullRequestActivity>(&cfg)?;
        export::<PullRequestDiffRevision>(&cfg)?;
        export::<PullRequestReadArgs>(&cfg)?;
        export::<PullRequestDiffArgs>(&cfg)?;
        export::<GitPreparePullRequestThreadArgs>(&cfg)?;
        export::<PullRequestOmittedFileStat>(&cfg)?;
        export::<PullRequestDiffResult>(&cfg)?;
        export::<PullRequestDiffFileContentsArgs>(&cfg)?;
        export::<PullRequestDiffFileContentsResult>(&cfg)?;
        export::<PullRequestLinkedThread>(&cfg)?;
        export::<PullRequestLinkedThreads>(&cfg)?;
        export::<MergeCapabilities>(&cfg)?;
        export::<ForgeProviderStatus>(&cfg)?;
        export::<ProviderAuth>(&cfg)?;
        export::<ProviderAccount>(&cfg)?;

        export::<RightPanelKind>(&cfg)?;
        export::<ScreenRunRequest>(&cfg)?;
        export::<ScreenRunResult>(&cfg)?;
        export::<SecretRequest>(&cfg)?;
        export::<SecretRequestAnswerInput>(&cfg)?;
        export::<SecretRequestFailureReason>(&cfg)?;
        export::<SecretScope>(&cfg)?;
        export::<SecretSourceKind>(&cfg)?;
        export::<SecretPlaintext>(&cfg)?;
        export::<ManagedSecretEntry>(&cfg)?;
        export::<McpAppRequestErrorReason>(&cfg)?;
        export::<WorktreesDirectoryStatus>(&cfg)?;
        export::<WorktreeMcpHandoffInput>(&cfg)?;
        export::<WorktreeMcpHandoffResult>(&cfg)?;
        // C5-12 stop_agents parts, also reached through ClientFrame and CommandValue.
        export::<StopAgentTarget>(&cfg)?;
        export::<StopAgentResult>(&cfg)?;
        export::<StopAgentStatus>(&cfg)?;
        // Preserve previously exported enum names even though the tagged unions no longer use
        // them directly.
        export::<ThreadOrganizeAction>(&cfg)?;
        export::<WorktreeSetupStatus>(&cfg)?;
        export::<WorktreeContinuationState>(&cfg)?;
        export::<WorktreeMcpSetupScriptStatus>(&cfg)?;
        export::<WorktreeMcpContinuationStatus>(&cfg)?;
        export::<WorktreeMcpStatusResult>(&cfg)?;
        export::<WorktreeMcpFailure>(&cfg)?;
        export::<WorktreeMcpBoundThread>(&cfg)?;
        export::<WorktreeMcpInventoryEntry>(&cfg)?;
        export::<WorktreeMcpInventoryInput>(&cfg)?;
        export::<WorktreeMcpInventoryResult>(&cfg)?;
        export::<WorktreeMcpRemoveInput>(&cfg)?;
        export::<WorktreeMcpRemoveResult>(&cfg)?;
        export::<WorktreeMcpCleanupInput>(&cfg)?;
        export::<WorktreeMcpCleanupEntry>(&cfg)?;
        export::<WorktreeMcpCleanupResult>(&cfg)?;
        export::<ThreadOrganizeInput>(&cfg)?;
        export::<ThreadOrganizeResult>(&cfg)?;
        export::<OrchestratorMcpThreadSearchInput>(&cfg)?;
        export::<OrchestratorMcpThreadSearchMatch>(&cfg)?;
        export::<OrchestratorMcpThreadSearchResult>(&cfg)?;
        export::<RequestSecretInput>(&cfg)?;
        export::<RequestSecretResult>(&cfg)?;
        export::<GlobalSkillsInventory>(&cfg)?;
        export::<SkillSource>(&cfg)?;
        export::<DesktopAppsListing>(&cfg)?;
        export::<NativeAppIconRef>(&cfg)?;
        export::<McpServerConfig>(&cfg)?;
        export::<McpServerInput>(&cfg)?;
        export::<McpOAuthStatusResponse>(&cfg)?;
        export::<McpOAuthLoginRequest>(&cfg)?;
        export::<McpOAuthLoginResponse>(&cfg)?;
        export::<McpOAuthRevokeRequest>(&cfg)?;
        export::<McpOAuthErrorBody>(&cfg)?;
        export::<BuiltInSkillName>(&cfg)?;
        export::<MemoryAccessCeiling>(&cfg)?;
        export::<MemoryFileEntry>(&cfg)?;
        export::<MemoryFileDocument>(&cfg)?;
        export::<MemorySearchResult>(&cfg)?;
        export::<MemoryEditResult>(&cfg)?;
        export::<MemoryRememberResult>(&cfg)?;
        export::<MemoryForgetResult>(&cfg)?;
        export::<MemorySourceResult>(&cfg)?;
        export::<MemoryBudgetSnapshot>(&cfg)?;
        export::<MemoryStatusSnapshot>(&cfg)?;
        export::<MemoryCompactResult>(&cfg)?;
        export::<MemoryRebuildIndexResult>(&cfg)?;
        export::<MemorySyncFrame>(&cfg)?;
        export::<MemorySyncOp>(&cfg)?;
        export::<MemorySyncStatusSnapshot>(&cfg)?;
        export::<CssSanitizerErrorCode>(&cfg)?;
        export::<CssSanitizerRejection>(&cfg)?;
        export::<EnvironmentThemeVariants>(&cfg)?;
        export::<EnvironmentThemeRecord>(&cfg)?;
        export::<MachineColorRecord>(&cfg)?;
        export::<ClientAppearanceSettings>(&cfg)?;
        export::<ClientAppearanceSettingsFile>(&cfg)?;
        export::<KeybindingEntry>(&cfg)?;
        export::<KeybindingsFile>(&cfg)?;
        export::<AppearanceThemeReadResult>(&cfg)?;
        export::<AppearanceThemeSetInput>(&cfg)?;
        export::<AppearanceThemeSetResult>(&cfg)?;
        export::<MachineColorSetInput>(&cfg)?;
        export::<MachineColorSetResult>(&cfg)?;
        export::<ReplyAddress>(&cfg)?;
        export::<SlackAuthMode>(&cfg)?;
        export::<SlackBotBinding>(&cfg)?;
        export::<SlackChannelScope>(&cfg)?;
        export::<SlackConnectionConfig>(&cfg)?;
        export::<SlackConnectionStatus>(&cfg)?;
        export::<SlackDeliveryError>(&cfg)?;
        export::<SlackLeaseState>(&cfg)?;
        export::<SlackOutboxEntry>(&cfg)?;
        export::<SlackOutboxStatus>(&cfg)?;
        export::<OwnerProfile>(&cfg)?;
        export::<AccountState>(&cfg)?;
        export::<EntitlementSnapshot>(&cfg)?;
        export::<EarlyAccessState>(&cfg)?;
        export::<EarlyAccessRedeemRequest>(&cfg)?;
        export::<EarlyAccessRedeemResult>(&cfg)?;
        export::<ConnectStatus>(&cfg)?;
        export::<ConnectInvite>(&cfg)?;
        export::<ConnectJoinResult>(&cfg)?;
        export::<ConnectLoginStart>(&cfg)?;
        export::<ConnectRevokeResult>(&cfg)?;
        export::<ConnectActionResult>(&cfg)?;
        export::<GuestShareRecord>(&cfg)?;
        export::<GuestShareCreateInput>(&cfg)?;
        export::<GuestShareSnapshotView>(&cfg)?;
        export::<WebhookIngressConfig>(&cfg)?;
        export::<WebhookIngressDecision>(&cfg)?;
        export::<MemoryDreamReport>(&cfg)?;
        export::<MemoryDreamPendingApproval>(&cfg)?;
        export::<TurnMemoryReceipt>(&cfg)?;
        export::<BotNoteSearchResult>(&cfg)?;
        export::<CodeRunRequest>(&cfg)?;
        export::<CodeRunLimitsInput>(&cfg)?;
        export::<ProviderCodeMode>(&cfg)?;
        export::<CodeCellApprovalMeta>(&cfg)?;
        export::<SidecarSlotState>(&cfg)?;
        export::<SidecarBackpressurePolicy>(&cfg)?;
        export::<SidecarSlotSummary>(&cfg)?;
        export::<SidecarEventEnvelope>(&cfg)?;
        export::<SidecarOutboundMessage>(&cfg)?;
        export::<SidecarHealthPayload>(&cfg)?;
        export::<ThreadDeleteReceipt>(&cfg)?;
        export::<PreviewFrameEvent>(&cfg)?;
        export::<PreviewFrameNoPicture>(&cfg)?;
        export::<PreviewFrameSurface>(&cfg)?;
        export::<LiveViewController>(&cfg)?;
        export::<LiveViewMouseAction>(&cfg)?;
        export::<LiveViewMouseButton>(&cfg)?;
        export::<LiveViewKeyAction>(&cfg)?;
        export::<LiveViewHistoryDirection>(&cfg)?;
        export::<LiveViewInputEvent>(&cfg)?;
        export::<LiveViewControlState>(&cfg)?;
        export::<LiveViewInputAck>(&cfg)?;
        export::<DevImportStatus>(&cfg)?;
        export::<DevImportSectionStatus>(&cfg)?;
        export::<DevImportReport>(&cfg)?;
        export::<GitPullRequest>(&cfg)?;
        export::<GitPullResult>(&cfg)?;
        export::<WidgetDisplayMode>(&cfg)?;
        export::<ThreadCardPullRequest>(&cfg)?;
        export::<MediaGenerateImageArgs>(&cfg)?;
        export::<MediaEditImageArgs>(&cfg)?;
        export::<MediaGenerateVideoArgs>(&cfg)?;
        export::<MediaGenerationResult>(&cfg)?;
        export::<MediaModelCapability>(&cfg)?;
        export::<MediaCapabilitiesResponse>(&cfg)?;
        export::<MediaSaveOutputArgs>(&cfg)?;
        export::<MediaSaveOutputResult>(&cfg)?;
        export::<MediaVideoKeyframe>(&cfg)?;
        export::<CompactMediaGenRef>(&cfg)?;
        let mut types = Files::new();
        read_tree(&dir, &dir, &mut types)?;
        Ok::<_, String>(types)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    let types = result?;

    let mut index = String::from(HEADER);
    for rel in types.keys() {
        index.push_str(&format!("export type * from \"./{rel}\";\n"));
    }
    index.push_str("export * from \"./limits.ts\";\n");

    let mut files = Files::new();
    for (rel, text) in types {
        files.insert(format!("{TS_DIR}/{rel}"), trim_line_ends(&text));
    }
    files.insert(format!("{TS_DIR}/index.ts"), index);
    files.insert(format!("{TS_DIR}/limits.ts"), render_limits());
    Ok(files)
}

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
        MAX_CHILDREN_PER_BOT,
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
fn safe_integer(schema: &mut Schema) {
    let Some(obj) = schema.as_object_mut() else {
        return;
    };
    fn tighten(obj: &mut serde_json::Map<String, serde_json::Value>, key: &str, bound: i128) {
        let keep = obj.get(key).and_then(|v| {
            v.as_i64()
                .map(i128::from)
                .or_else(|| v.as_u64().map(i128::from))
                .or_else(|| v.as_f64().map(|f| f as i128))
        });
        let tighter = match keep {
            Some(existing) if key == "maximum" => existing.min(bound),
            Some(existing) => existing.max(bound),
            None => bound,
        };
        obj.insert(key.into(), serde_json::Value::from(tighter as i64));
    }
    match obj.get("format").and_then(|f| f.as_str()) {
        Some("uint64") => {
            tighten(obj, "maximum", limits::MAX_SAFE_WIRE_INTEGER as i128);
        }
        Some("uint32") => {
            tighten(obj, "maximum", u32::MAX as i128);
        }
        Some("int64") => {
            tighten(obj, "maximum", limits::MAX_SAFE_WIRE_INTEGER as i128);
            tighten(obj, "minimum", -(limits::MAX_SAFE_WIRE_INTEGER as i128));
        }
        _ => {}
    }
}

/// Rebuild objects with sorted keys so output does not depend on serde_json's map feature.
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
pub fn schema_value<T: JsonSchema>() -> serde_json::Value {
    let generator = SchemaSettings::draft2020_12()
        .with_transform(RecursiveTransform(safe_integer))
        .into_generator();
    sorted(generator.into_root_schema_for::<T>().to_value())
}

fn schema_file<T: JsonSchema>(files: &mut Files, name: &str) {
    let text = serde_json::to_string_pretty(&schema_value::<T>()).expect("schema serializes");
    files.insert(format!("{SCHEMA_DIR}/{name}.schema.json"), text + "\n");
}

/// One schema file per root in [ROOTS].
pub fn render_json_schemas() -> Files {
    let mut files = Files::new();
    schema_file::<BotProfile>(&mut files, "BotProfile");
    schema_file::<BotProposal>(&mut files, "BotProposal");
    schema_file::<CardFile>(&mut files, "CardFile");
    schema_file::<ChannelAttentionEvent>(&mut files, "ChannelAttentionEvent");
    schema_file::<DecisionAnswerInput>(&mut files, "DecisionAnswerInput");
    schema_file::<DecisionEscalateInput>(&mut files, "DecisionEscalateInput");
    schema_file::<DecisionItem>(&mut files, "DecisionItem");
    schema_file::<DecisionRequestInput>(&mut files, "DecisionRequestInput");
    schema_file::<DeviceSettings>(&mut files, "DeviceSettings");
    schema_file::<ProviderProbeResult>(&mut files, "ProviderProbeResult");
    schema_file::<ServerProviderEntry>(&mut files, "ServerProviderEntry");
    schema_file::<ClientFrame>(&mut files, "ClientFrame");
    schema_file::<Fold>(&mut files, "Fold");
    schema_file::<GoatProjectFile>(&mut files, "GoatProjectFile");
    schema_file::<HostSettingsFile>(&mut files, "HostSettingsFile");
    schema_file::<ProjectSearchEntriesInput>(&mut files, "ProjectSearchEntriesInput");
    schema_file::<ProjectSearchEntriesResult>(&mut files, "ProjectSearchEntriesResult");
    schema_file::<ProjectSearchContentsInput>(&mut files, "ProjectSearchContentsInput");
    schema_file::<ProjectSearchContentsResult>(&mut files, "ProjectSearchContentsResult");
    schema_file::<ProjectEntriesFailure>(&mut files, "ProjectEntriesFailure");
    schema_file::<ProjectsFile>(&mut files, "ProjectsFile");
    schema_file::<Project>(&mut files, "Project");
    schema_file::<ProjectCloneInput>(&mut files, "ProjectCloneInput");
    schema_file::<ProjectCloneResult>(&mut files, "ProjectCloneResult");
    schema_file::<ProjectCloneSnapshot>(&mut files, "ProjectCloneSnapshot");
    schema_file::<ProjectCloneStarted>(&mut files, "ProjectCloneStarted");
    schema_file::<ProjectCloneActionResult>(&mut files, "ProjectCloneActionResult");
    schema_file::<ProjectCreateInput>(&mut files, "ProjectCreateInput");
    schema_file::<ProjectCreateResult>(&mut files, "ProjectCreateResult");
    schema_file::<ProjectDeleteInput>(&mut files, "ProjectDeleteInput");
    schema_file::<ProjectOpened>(&mut files, "ProjectOpened");
    schema_file::<ProjectListInput>(&mut files, "ProjectListInput");
    schema_file::<ProjectListResult>(&mut files, "ProjectListResult");
    schema_file::<ProjectReadInput>(&mut files, "ProjectReadInput");
    schema_file::<ProjectReadResult>(&mut files, "ProjectReadResult");
    schema_file::<ProjectUpdateInput>(&mut files, "ProjectUpdateInput");
    schema_file::<HostFrame>(&mut files, "HostFrame");
    schema_file::<MeshCache>(&mut files, "MeshCache");
    schema_file::<StorageCleanupSettings>(&mut files, "StorageCleanupSettings");
    schema_file::<StorageCleanupReport>(&mut files, "StorageCleanupReport");
    schema_file::<StorageCleanupRun>(&mut files, "StorageCleanupRun");
    schema_file::<ThreadWorkspaceStatus>(&mut files, "ThreadWorkspaceStatus");
    schema_file::<ThreadWorkspaceRestoreResult>(&mut files, "ThreadWorkspaceRestoreResult");
    schema_file::<WorktreeCleanupPreview>(&mut files, "WorktreeCleanupPreview");
    schema_file::<WorktreeSnapshot>(&mut files, "WorktreeSnapshot");
    schema_file::<WorktreeInventory>(&mut files, "WorktreeInventory");
    schema_file::<WorktreeInventoryRow>(&mut files, "WorktreeInventoryRow");
    schema_file::<WorktreeInventoryThread>(&mut files, "WorktreeInventoryThread");
    schema_file::<WorktreeInventoryCleanup>(&mut files, "WorktreeInventoryCleanup");
    schema_file::<WorktreeSnapshotRow>(&mut files, "WorktreeSnapshotRow");
    schema_file::<WorktreeRemoval>(&mut files, "WorktreeRemoval");
    schema_file::<ThreadWorkspaceRestoreFailure>(&mut files, "ThreadWorkspaceRestoreFailure");
    schema_file::<WorktreeCleanup>(&mut files, "WorktreeCleanup");
    schema_file::<WorktreeCleanupRules>(&mut files, "WorktreeCleanupRules");
    schema_file::<WorktreeCleanupPatch>(&mut files, "WorktreeCleanupPatch");
    schema_file::<StorageCleanupSettingsPatch>(&mut files, "StorageCleanupSettingsPatch");
    schema_file::<StorageCleanupReportEntry>(&mut files, "StorageCleanupReportEntry");
    schema_file::<PhoneRow>(&mut files, "PhoneRow");
    schema_file::<PhoneInvite>(&mut files, "PhoneInvite");
    schema_file::<PhoneTrustLevel>(&mut files, "PhoneTrustLevel");
    schema_file::<AttachmentUploadRequest>(&mut files, "AttachmentUploadRequest");
    schema_file::<AttachmentUploadUrl>(&mut files, "AttachmentUploadUrl");
    schema_file::<ComputerUsePermissions>(&mut files, "ComputerUsePermissions");
    schema_file::<MeshCacheEntry>(&mut files, "MeshCacheEntry");
    schema_file::<ThreadStartMcpInput>(&mut files, "ThreadStartMcpInput");
    schema_file::<ThreadStartMcpResult>(&mut files, "ThreadStartMcpResult");
    schema_file::<ThreadLaunchMcpInput>(&mut files, "ThreadLaunchMcpInput");
    schema_file::<ThreadLaunchMcpResult>(&mut files, "ThreadLaunchMcpResult");
    schema_file::<ThreadReplyWait>(&mut files, "ThreadReplyWait");
    schema_file::<ThreadReplyOutcome>(&mut files, "ThreadReplyOutcome");
    schema_file::<ThreadRepliesSnapshot>(&mut files, "ThreadRepliesSnapshot");
    schema_file::<ThreadRepliesInbox>(&mut files, "ThreadRepliesInbox");
    schema_file::<ReviewFindingsRecordMcpInput>(&mut files, "ReviewFindingsRecordMcpInput");
    schema_file::<ReviewFindingsRecordMcpResult>(&mut files, "ReviewFindingsRecordMcpResult");
    schema_file::<PullRequestActionMcpInput>(&mut files, "PullRequestActionMcpInput");
    schema_file::<PullRequestActionMcpResult>(&mut files, "PullRequestActionMcpResult");
    schema_file::<MachineRef>(&mut files, "MachineRef");
    schema_file::<MachineDecommissionRecord>(&mut files, "MachineDecommissionRecord");
    schema_file::<MachineDecommissionOptions>(&mut files, "MachineDecommissionOptions");
    schema_file::<MachineStatus>(&mut files, "MachineStatus");
    schema_file::<HostSample>(&mut files, "HostSample");
    schema_file::<FleetMachineWork>(&mut files, "FleetMachineWork");
    schema_file::<FleetAgentWork>(&mut files, "FleetAgentWork");
    schema_file::<FleetMachine>(&mut files, "FleetMachine");
    schema_file::<FleetSnapshot>(&mut files, "FleetSnapshot");
    schema_file::<FleetRelayUsage>(&mut files, "FleetRelayUsage");
    schema_file::<FleetAlert>(&mut files, "FleetAlert");
    schema_file::<FleetSummary>(&mut files, "FleetSummary");
    schema_file::<FleetMachineSummary>(&mut files, "FleetMachineSummary");
    schema_file::<MeshHello>(&mut files, "MeshHello");
    schema_file::<PeerFrame>(&mut files, "PeerFrame");
    schema_file::<HostJsonFile>(&mut files, "HostJsonFile");
    schema_file::<ServerOwnerLogLine>(&mut files, "ServerOwnerLogLine");
    schema_file::<HostEngineGroup>(&mut files, "HostEngineGroup");
    schema_file::<DirectRoute>(&mut files, "DirectRoute");
    schema_file::<HostPressureReason>(&mut files, "HostPressureReason");
    schema_file::<ProviderRouteHealth>(&mut files, "ProviderRouteHealth");
    schema_file::<HostPressure>(&mut files, "HostPressure");
    schema_file::<HostDiskPressure>(&mut files, "HostDiskPressure");
    schema_file::<HostAdmission>(&mut files, "HostAdmission");
    schema_file::<LogEvent>(&mut files, "LogEvent");
    schema_file::<LogHeader>(&mut files, "LogHeader");
    schema_file::<LogLine>(&mut files, "LogLine");
    schema_file::<ProviderCapabilities>(&mut files, "ProviderCapabilities");
    schema_file::<ThreadCard>(&mut files, "ThreadCard");
    schema_file::<TurnItem>(&mut files, "TurnItem");
    schema_file::<TurnItemBody>(&mut files, "TurnItemBody");
    schema_file::<AgentCursorSnapshot>(&mut files, "AgentCursorSnapshot");
    schema_file::<DiffScope>(&mut files, "DiffScope");
    schema_file::<EngineDiagnosis>(&mut files, "EngineDiagnosis");
    schema_file::<ProviderUsageSnapshot>(&mut files, "ProviderUsageSnapshot");
    schema_file::<UsageLedgerSnapshot>(&mut files, "UsageLedgerSnapshot");
    schema_file::<PullRequestDetailTab>(&mut files, "PullRequestDetailTab");
    schema_file::<PullRequestListState>(&mut files, "PullRequestListState");
    schema_file::<PullRequestInvolvement>(&mut files, "PullRequestInvolvement");
    schema_file::<PullRequestListCursor>(&mut files, "PullRequestListCursor");
    schema_file::<PullRequestListResult>(&mut files, "PullRequestListResult");
    schema_file::<PullRequestSummary>(&mut files, "PullRequestSummary");
    schema_file::<PullRequestRef>(&mut files, "PullRequestRef");
    schema_file::<PullRequestDetail>(&mut files, "PullRequestDetail");
    schema_file::<IssueDetail>(&mut files, "IssueDetail");
    schema_file::<IssueCommentPage>(&mut files, "IssueCommentPage");
    schema_file::<IssueSearchPage>(&mut files, "IssueSearchPage");
    schema_file::<IssueListItem>(&mut files, "IssueListItem");
    schema_file::<RequiredCheckPolicyState>(&mut files, "RequiredCheckPolicyState");
    schema_file::<RequiredCheckContext>(&mut files, "RequiredCheckContext");
    schema_file::<RequiredCheckApp>(&mut files, "RequiredCheckApp");
    schema_file::<RequiredCheckPolicy>(&mut files, "RequiredCheckPolicy");
    schema_file::<PullRequestMergeQueueRemoval>(&mut files, "PullRequestMergeQueueRemoval");
    schema_file::<PullRequestMergeQueue>(&mut files, "PullRequestMergeQueue");
    schema_file::<PullRequestClosingIssue>(&mut files, "PullRequestClosingIssue");
    schema_file::<PullRequestClosingIssues>(&mut files, "PullRequestClosingIssues");
    schema_file::<PullRequestPermissionsResult>(&mut files, "PullRequestPermissionsResult");
    schema_file::<IssueWriteInput>(&mut files, "IssueWriteInput");
    schema_file::<IssueWriteResult>(&mut files, "IssueWriteResult");
    schema_file::<PullRequestActionInput>(&mut files, "PullRequestActionInput");
    schema_file::<PullRequestUpdateInput>(&mut files, "PullRequestUpdateInput");
    schema_file::<PullRequestCommentInput>(&mut files, "PullRequestCommentInput");
    schema_file::<PullRequestCommentUpdateInput>(&mut files, "PullRequestCommentUpdateInput");
    schema_file::<PullRequestSubmitReviewInput>(&mut files, "PullRequestSubmitReviewInput");
    schema_file::<PullRequestThreadReplyInput>(&mut files, "PullRequestThreadReplyInput");
    schema_file::<PullRequestThreadResolutionInput>(&mut files, "PullRequestThreadResolutionInput");
    schema_file::<PullRequestReactionInput>(&mut files, "PullRequestReactionInput");
    schema_file::<PullRequestFileViewedInput>(&mut files, "PullRequestFileViewedInput");
    schema_file::<PullRequestReviewerCandidatesInput>(
        &mut files,
        "PullRequestReviewerCandidatesInput",
    );
    schema_file::<PullRequestAssigneeCandidatesInput>(
        &mut files,
        "PullRequestAssigneeCandidatesInput",
    );
    schema_file::<PullRequestReviewerRequestInput>(&mut files, "PullRequestReviewerRequestInput");
    schema_file::<PullRequestLabelChangeInput>(&mut files, "PullRequestLabelChangeInput");
    schema_file::<PullRequestAssigneeChangeInput>(&mut files, "PullRequestAssigneeChangeInput");
    schema_file::<PullRequestReviewerCandidateList>(&mut files, "PullRequestReviewerCandidateList");
    schema_file::<PullRequestLabelCandidateList>(&mut files, "PullRequestLabelCandidateList");
    schema_file::<PullRequestAssigneeCandidateList>(&mut files, "PullRequestAssigneeCandidateList");
    schema_file::<PullRequestMilestoneCandidatesInput>(
        &mut files,
        "PullRequestMilestoneCandidatesInput",
    );
    schema_file::<PullRequestMilestoneChangeInput>(&mut files, "PullRequestMilestoneChangeInput");
    schema_file::<PullRequestMilestoneCandidateList>(
        &mut files,
        "PullRequestMilestoneCandidateList",
    );
    schema_file::<PullRequestCheck>(&mut files, "PullRequestCheck");
    schema_file::<PullRequestReactionContent>(&mut files, "PullRequestReactionContent");
    schema_file::<PullRequestCommentKind>(&mut files, "PullRequestCommentKind");
    schema_file::<PullRequestDiffSide>(&mut files, "PullRequestDiffSide");
    schema_file::<PullRequestChangeType>(&mut files, "PullRequestChangeType");
    schema_file::<PullRequestReaction>(&mut files, "PullRequestReaction");
    schema_file::<PullRequestComment>(&mut files, "PullRequestComment");
    schema_file::<PullRequestThreadComment>(&mut files, "PullRequestThreadComment");
    schema_file::<PullRequestReviewThread>(&mut files, "PullRequestReviewThread");
    schema_file::<PullRequestOverviewThread>(&mut files, "PullRequestOverviewThread");
    schema_file::<PullRequestCommit>(&mut files, "PullRequestCommit");
    schema_file::<PullRequestActivity>(&mut files, "PullRequestActivity");
    schema_file::<PullRequestDiffRevision>(&mut files, "PullRequestDiffRevision");
    schema_file::<PullRequestReadArgs>(&mut files, "PullRequestReadArgs");
    schema_file::<PullRequestDiffArgs>(&mut files, "PullRequestDiffArgs");
    schema_file::<GitPreparePullRequestThreadArgs>(&mut files, "GitPreparePullRequestThreadArgs");
    schema_file::<PullRequestOmittedFileStat>(&mut files, "PullRequestOmittedFileStat");
    schema_file::<PullRequestDiffResult>(&mut files, "PullRequestDiffResult");
    schema_file::<PullRequestDiffFileContentsArgs>(&mut files, "PullRequestDiffFileContentsArgs");
    schema_file::<PullRequestDiffFileContentsResult>(
        &mut files,
        "PullRequestDiffFileContentsResult",
    );
    schema_file::<PullRequestLinkedThread>(&mut files, "PullRequestLinkedThread");
    schema_file::<PullRequestLinkedThreads>(&mut files, "PullRequestLinkedThreads");
    schema_file::<MergeCapabilities>(&mut files, "MergeCapabilities");
    schema_file::<ForgeProviderStatus>(&mut files, "ForgeProviderStatus");
    schema_file::<ProviderAuth>(&mut files, "ProviderAuth");
    schema_file::<ProviderAccount>(&mut files, "ProviderAccount");

    schema_file::<RightPanelKind>(&mut files, "RightPanelKind");
    schema_file::<ScreenRunRequest>(&mut files, "ScreenRunRequest");
    schema_file::<ScreenRunResult>(&mut files, "ScreenRunResult");
    schema_file::<SecretRequest>(&mut files, "SecretRequest");
    schema_file::<SecretRequestAnswerInput>(&mut files, "SecretRequestAnswerInput");
    schema_file::<SecretRequestFailureReason>(&mut files, "SecretRequestFailureReason");
    schema_file::<McpAppRequestErrorReason>(&mut files, "McpAppRequestErrorReason");
    schema_file::<WorktreesDirectoryStatus>(&mut files, "WorktreesDirectoryStatus");
    schema_file::<WorktreeMcpHandoffInput>(&mut files, "WorktreeMcpHandoffInput");
    schema_file::<WorktreeMcpHandoffResult>(&mut files, "WorktreeMcpHandoffResult");
    schema_file::<WorktreeMcpSetupScriptStatus>(&mut files, "WorktreeMcpSetupScriptStatus");
    schema_file::<WorktreeMcpContinuationStatus>(&mut files, "WorktreeMcpContinuationStatus");
    schema_file::<WorktreeMcpStatusResult>(&mut files, "WorktreeMcpStatusResult");
    schema_file::<WorktreeMcpFailure>(&mut files, "WorktreeMcpFailure");
    schema_file::<WorktreeMcpBoundThread>(&mut files, "WorktreeMcpBoundThread");
    schema_file::<WorktreeMcpInventoryEntry>(&mut files, "WorktreeMcpInventoryEntry");
    schema_file::<WorktreeMcpInventoryInput>(&mut files, "WorktreeMcpInventoryInput");
    schema_file::<WorktreeMcpInventoryResult>(&mut files, "WorktreeMcpInventoryResult");
    schema_file::<WorktreeMcpRemoveInput>(&mut files, "WorktreeMcpRemoveInput");
    schema_file::<WorktreeMcpRemoveResult>(&mut files, "WorktreeMcpRemoveResult");
    schema_file::<WorktreeMcpCleanupInput>(&mut files, "WorktreeMcpCleanupInput");
    schema_file::<WorktreeMcpCleanupEntry>(&mut files, "WorktreeMcpCleanupEntry");
    schema_file::<WorktreeMcpCleanupResult>(&mut files, "WorktreeMcpCleanupResult");
    schema_file::<ThreadOrganizeInput>(&mut files, "ThreadOrganizeInput");
    schema_file::<ThreadOrganizeResult>(&mut files, "ThreadOrganizeResult");
    schema_file::<OrchestratorMcpThreadSearchInput>(&mut files, "OrchestratorMcpThreadSearchInput");
    schema_file::<OrchestratorMcpThreadSearchMatch>(&mut files, "OrchestratorMcpThreadSearchMatch");
    schema_file::<OrchestratorMcpThreadSearchResult>(
        &mut files,
        "OrchestratorMcpThreadSearchResult",
    );
    schema_file::<RequestSecretInput>(&mut files, "RequestSecretInput");
    schema_file::<RequestSecretResult>(&mut files, "RequestSecretResult");
    schema_file::<GlobalSkillsInventory>(&mut files, "GlobalSkillsInventory");
    schema_file::<DesktopAppsListing>(&mut files, "DesktopAppsListing");
    schema_file::<McpServerConfig>(&mut files, "McpServerConfig");
    schema_file::<McpServerInput>(&mut files, "McpServerInput");
    schema_file::<McpOAuthStatusResponse>(&mut files, "McpOAuthStatusResponse");
    schema_file::<McpOAuthLoginRequest>(&mut files, "McpOAuthLoginRequest");
    schema_file::<McpOAuthLoginResponse>(&mut files, "McpOAuthLoginResponse");
    schema_file::<McpOAuthRevokeRequest>(&mut files, "McpOAuthRevokeRequest");
    schema_file::<McpOAuthErrorBody>(&mut files, "McpOAuthErrorBody");
    schema_file::<MemoryFileEntry>(&mut files, "MemoryFileEntry");
    schema_file::<MemoryFileDocument>(&mut files, "MemoryFileDocument");
    schema_file::<MemorySearchResult>(&mut files, "MemorySearchResult");
    schema_file::<MemoryEditResult>(&mut files, "MemoryEditResult");
    schema_file::<MemoryRememberResult>(&mut files, "MemoryRememberResult");
    schema_file::<MemoryForgetResult>(&mut files, "MemoryForgetResult");
    schema_file::<MemorySourceResult>(&mut files, "MemorySourceResult");
    schema_file::<MemoryBudgetSnapshot>(&mut files, "MemoryBudgetSnapshot");
    schema_file::<MemoryStatusSnapshot>(&mut files, "MemoryStatusSnapshot");
    schema_file::<MemoryCompactResult>(&mut files, "MemoryCompactResult");
    schema_file::<MemoryRebuildIndexResult>(&mut files, "MemoryRebuildIndexResult");
    schema_file::<MemorySyncFrame>(&mut files, "MemorySyncFrame");
    schema_file::<MemorySyncOp>(&mut files, "MemorySyncOp");
    schema_file::<MemorySyncStatusSnapshot>(&mut files, "MemorySyncStatusSnapshot");
    schema_file::<CssSanitizerRejection>(&mut files, "CssSanitizerRejection");
    schema_file::<ClientAppearanceSettingsFile>(&mut files, "ClientAppearanceSettingsFile");
    schema_file::<KeybindingsFile>(&mut files, "KeybindingsFile");
    schema_file::<AppearanceThemeReadResult>(&mut files, "AppearanceThemeReadResult");
    schema_file::<AppearanceThemeSetInput>(&mut files, "AppearanceThemeSetInput");
    schema_file::<AppearanceThemeSetResult>(&mut files, "AppearanceThemeSetResult");
    schema_file::<MachineColorSetInput>(&mut files, "MachineColorSetInput");
    schema_file::<MachineColorSetResult>(&mut files, "MachineColorSetResult");
    schema_file::<ReplyAddress>(&mut files, "ReplyAddress");
    schema_file::<SlackAuthMode>(&mut files, "SlackAuthMode");
    schema_file::<SlackBotBinding>(&mut files, "SlackBotBinding");
    schema_file::<SlackChannelScope>(&mut files, "SlackChannelScope");
    schema_file::<SlackConnectionConfig>(&mut files, "SlackConnectionConfig");
    schema_file::<SlackConnectionStatus>(&mut files, "SlackConnectionStatus");
    schema_file::<SlackDeliveryError>(&mut files, "SlackDeliveryError");
    schema_file::<SlackLeaseState>(&mut files, "SlackLeaseState");
    schema_file::<SlackOutboxEntry>(&mut files, "SlackOutboxEntry");
    schema_file::<SlackOutboxStatus>(&mut files, "SlackOutboxStatus");
    schema_file::<OwnerProfile>(&mut files, "OwnerProfile");
    schema_file::<AccountState>(&mut files, "AccountState");
    schema_file::<EntitlementSnapshot>(&mut files, "EntitlementSnapshot");
    schema_file::<EarlyAccessState>(&mut files, "EarlyAccessState");
    schema_file::<EarlyAccessRedeemRequest>(&mut files, "EarlyAccessRedeemRequest");
    schema_file::<EarlyAccessRedeemResult>(&mut files, "EarlyAccessRedeemResult");
    schema_file::<ConnectStatus>(&mut files, "ConnectStatus");
    schema_file::<ConnectInvite>(&mut files, "ConnectInvite");
    schema_file::<GuestShareRecord>(&mut files, "GuestShareRecord");
    schema_file::<GuestShareCreateInput>(&mut files, "GuestShareCreateInput");
    schema_file::<GuestShareSnapshotView>(&mut files, "GuestShareSnapshotView");
    schema_file::<WebhookIngressConfig>(&mut files, "WebhookIngressConfig");
    schema_file::<WebhookIngressDecision>(&mut files, "WebhookIngressDecision");
    schema_file::<MemoryDreamReport>(&mut files, "MemoryDreamReport");
    schema_file::<MemoryDreamPendingApproval>(&mut files, "MemoryDreamPendingApproval");
    schema_file::<TurnMemoryReceipt>(&mut files, "TurnMemoryReceipt");
    schema_file::<BotNoteSearchResult>(&mut files, "BotNoteSearchResult");
    schema_file::<CodeRunRequest>(&mut files, "CodeRunRequest");
    schema_file::<CodeRunLimitsInput>(&mut files, "CodeRunLimitsInput");
    schema_file::<ProviderCodeMode>(&mut files, "ProviderCodeMode");
    schema_file::<CodeCellApprovalMeta>(&mut files, "CodeCellApprovalMeta");
    schema_file::<SidecarSlotState>(&mut files, "SidecarSlotState");
    schema_file::<SidecarBackpressurePolicy>(&mut files, "SidecarBackpressurePolicy");
    schema_file::<SidecarSlotSummary>(&mut files, "SidecarSlotSummary");
    schema_file::<SidecarEventEnvelope>(&mut files, "SidecarEventEnvelope");
    schema_file::<SidecarOutboundMessage>(&mut files, "SidecarOutboundMessage");
    schema_file::<SidecarHealthPayload>(&mut files, "SidecarHealthPayload");
    schema_file::<DevImportStatus>(&mut files, "DevImportStatus");
    schema_file::<DevImportSectionStatus>(&mut files, "DevImportSectionStatus");
    schema_file::<DevImportReport>(&mut files, "DevImportReport");
    schema_file::<GitPullRequest>(&mut files, "GitPullRequest");
    schema_file::<GitPullResult>(&mut files, "GitPullResult");
    schema_file::<ThreadCardPullRequest>(&mut files, "ThreadCardPullRequest");
    schema_file::<MediaGenerateImageArgs>(&mut files, "MediaGenerateImageArgs");
    schema_file::<MediaEditImageArgs>(&mut files, "MediaEditImageArgs");
    schema_file::<MediaGenerateVideoArgs>(&mut files, "MediaGenerateVideoArgs");
    schema_file::<MediaGenerationResult>(&mut files, "MediaGenerationResult");
    schema_file::<MediaModelCapability>(&mut files, "MediaModelCapability");
    schema_file::<MediaCapabilitiesResponse>(&mut files, "MediaCapabilitiesResponse");
    schema_file::<MediaSaveOutputArgs>(&mut files, "MediaSaveOutputArgs");
    schema_file::<MediaSaveOutputResult>(&mut files, "MediaSaveOutputResult");
    schema_file::<MediaVideoKeyframe>(&mut files, "MediaVideoKeyframe");
    schema_file::<CompactMediaGenRef>(&mut files, "CompactMediaGenRef");
    files
}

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
            serde_json::to_string_pretty(&sorted(value)).expect("fixture JSON")
        ));
    }
    files.insert(FIXTURE_TS.into(), fixture_module);
    Ok(files)
}

/// Generated compile-time TypeScript checks for canonical and derived fixtures.
pub const FIXTURE_TS: &str = "packages/contracts-rs/test/fixtures.gen.ts";

/// A named JSON fixture. Names are snake_case and unique within each root.
#[derive(Debug, Clone)]
pub struct Fixture {
    pub root: String,
    pub name: String,
    pub value: serde_json::Value,
}

/// Load canonical fixtures and derive the nested root fixtures in a deterministic order.
pub fn load_fixtures() -> Result<Vec<Fixture>, String> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut files = Files::new();
    for root in [
        "mesh_cache",
        "mesh_cache_entry",
        "thread_start_mcp_input",
        "thread_start_mcp_result",
        "thread_launch_mcp_input",
        "thread_launch_mcp_result",
        "thread_reply_wait",
        "thread_reply_outcome",
        "thread_replies_snapshot",
        "thread_replies_inbox",
        "review_findings_record_mcp_input",
        "review_findings_record_mcp_result",
        "pull_request_action_mcp_input",
        "pull_request_action_mcp_result",
        "machine_ref",
        "machine_decommission_record",
        "machine_decommission_options",
        "direct_route",
        "host_engine_group",
        "server_owner_log_line",
        "machine_status",
        "host_sample",
        "fleet_machine_work",
        "fleet_agent_work",
        "fleet_machine",
        "fleet_snapshot",
        "fleet_relay_usage",
        "fleet_alert",
        "fleet_summary",
        "fleet_machine_summary",
        "storage_cleanup_settings",
        "storage_cleanup_report",
        "storage_cleanup_run",
        "thread_workspace_status",
        "thread_workspace_restore_result",
        "worktree_cleanup_preview",
        "worktree_snapshot",
        "worktree_inventory",
        "worktree_inventory_row",
        "worktree_inventory_thread",
        "worktree_inventory_cleanup",
        "worktree_snapshot_row",
        "worktree_removal",
        "thread_workspace_restore_failure",
        "worktree_cleanup",
        "worktree_cleanup_rules",
        "worktree_cleanup_patch",
        "storage_cleanup_settings_patch",
        "storage_cleanup_report_entry",
        "phone_row",
        "phone_invite",
        "phone_trust_level",
        "attachment_upload_request",
        "attachment_upload_url",
        "computer_use_permissions",
        "mesh_hello",
        "peer_frame",
        "host_json_file",
        "log_line",
        "log_header",
        "client_frame",
        "host_frame",
        "host_pressure_reason",
        "provider_route_health",
        "host_pressure",
        "host_disk_pressure",
        "host_admission",
        "provider_capabilities",
        "thread_card",
        "card_file",
        "bot_profile",
        "bot_proposal",
        "channel_attention_event",
        "decision_answer_input",
        "decision_escalate_input",
        "decision_item",
        "decision_request_input",
        "provider_probe_result",
        "server_provider_entry",
        "goat_project_file",
        "projects_file",
        "project",
        "project_clone_input",
        "project_clone_result",
        "project_clone_snapshot",
        "project_clone_started",
        "project_clone_action_result",
        "project_create_input",
        "project_create_result",
        "project_opened",
        "project_delete_input",
        "project_list_input",
        "project_list_result",
        "project_read_input",
        "project_read_result",
        "project_search_entries_input",
        "project_search_entries_result",
        "project_search_contents_input",
        "project_search_contents_result",
        "project_entries_failure",
        "project_update_input",
        "device_settings",
        "host_settings_file",
        "agent_cursor_snapshot",
        "diff_scope",
        "engine_diagnosis",
        "provider_usage_snapshot",
        "usage_ledger_snapshot",
        "pull_request_permissions_result",
        "issue_write_input",
        "issue_write_result",
        "pull_request_action_input",
        "pull_request_update_input",
        "pull_request_comment_input",
        "pull_request_comment_update_input",
        "pull_request_submit_review_input",
        "pull_request_thread_reply_input",
        "pull_request_thread_resolution_input",
        "pull_request_reaction_input",
        "pull_request_file_viewed_input",
        "pull_request_reviewer_candidates_input",
        "pull_request_assignee_candidates_input",
        "pull_request_reviewer_request_input",
        "pull_request_label_change_input",
        "pull_request_assignee_change_input",
        "pull_request_reviewer_candidate_list",
        "pull_request_label_candidate_list",
        "pull_request_assignee_candidate_list",
        "pull_request_milestone_candidates_input",
        "pull_request_milestone_change_input",
        "pull_request_milestone_candidate_list",
        "pull_request_detail_tab",
        "pull_request_list_state",
        "pull_request_involvement",
        "pull_request_list_cursor",
        "pull_request_list_result",
        "pull_request_summary",
        "pull_request_ref",
        "pull_request_detail",
        "issue_detail",
        "issue_comment_page",
        "issue_search_page",
        "issue_list_item",
        "required_check_policy_state",
        "required_check_context",
        "required_check_app",
        "required_check_policy",
        "pull_request_merge_queue_removal",
        "pull_request_merge_queue",
        "pull_request_closing_issue",
        "pull_request_closing_issues",
        "pull_request_check",
        "pull_request_reaction_content",
        "pull_request_comment_kind",
        "pull_request_diff_side",
        "pull_request_change_type",
        "pull_request_reaction",
        "pull_request_comment",
        "pull_request_thread_comment",
        "pull_request_review_thread",
        "pull_request_overview_thread",
        "pull_request_commit",
        "pull_request_activity",
        "pull_request_diff_revision",
        "pull_request_read_args",
        "pull_request_diff_args",
        "git_prepare_pull_request_thread_args",
        "pull_request_omitted_file_stat",
        "pull_request_diff_result",
        "pull_request_diff_file_contents_args",
        "pull_request_diff_file_contents_result",
        "pull_request_linked_thread",
        "pull_request_linked_threads",
        "merge_capabilities",
        "forge_provider_status",
        "provider_auth",
        "provider_account",
        "right_panel_kind",
        "screen_run_request",
        "screen_run_result",
        "secret_request",
        "secret_request_answer_input",
        "secret_request_failure_reason",
        "mcp_app_request_error_reason",
        "worktrees_directory_status",
        "worktree_mcp_handoff_input",
        "worktree_mcp_handoff_result",
        "worktree_mcp_setup_script_status",
        "worktree_mcp_continuation_status",
        "worktree_mcp_status_result",
        "worktree_mcp_failure",
        "worktree_mcp_bound_thread",
        "worktree_mcp_inventory_entry",
        "worktree_mcp_inventory_input",
        "worktree_mcp_inventory_result",
        "worktree_mcp_remove_input",
        "worktree_mcp_remove_result",
        "worktree_mcp_cleanup_input",
        "worktree_mcp_cleanup_entry",
        "worktree_mcp_cleanup_result",
        "thread_organize_input",
        "thread_organize_result",
        "orchestrator_mcp_thread_search_input",
        "orchestrator_mcp_thread_search_match",
        "orchestrator_mcp_thread_search_result",
        "request_secret_input",
        "request_secret_result",
        "global_skills_inventory",
        "desktop_apps_listing",
        "mcp_server_config",
        "mcp_server_input",
        "memory_file_entry",
        "memory_file_document",
        "memory_search_result",
        "memory_edit_result",
        "memory_remember_result",
        "memory_forget_result",
        "memory_source_result",
        "memory_budget_snapshot",
        "memory_status_snapshot",
        "memory_compact_result",
        "memory_rebuild_index_result",
        "memory_sync_frame",
        "memory_sync_op",
        "memory_sync_status_snapshot",
        "css_sanitizer_rejection",
        "client_appearance_settings_file",
        "keybindings_file",
        "appearance_theme_read_result",
        "appearance_theme_set_input",
        "appearance_theme_set_result",
        "machine_color_set_input",
        "machine_color_set_result",
        "reply_address",
        "slack_auth_mode",
        "slack_bot_binding",
        "slack_channel_scope",
        "slack_connection_config",
        "slack_connection_status",
        "slack_delivery_error",
        "slack_lease_state",
        "slack_outbox_entry",
        "slack_outbox_status",
        "owner_profile",
        "account_state",
        "entitlement_snapshot",
        "early_access_state",
        "early_access_redeem_request",
        "early_access_redeem_result",
        "connect_status",
        "connect_invite",
        "guest_share_record",
        "guest_share_create_input",
        "guest_share_snapshot_view",
        "webhook_ingress_config",
        "webhook_ingress_decision",
        "memory_dream_report",
        "memory_dream_pending_approval",
        "turn_memory_receipt",
        "bot_note_search_result",
        "code_run_request",
        "code_run_limits_input",
        "provider_code_mode",
        "code_cell_approval_meta",
        "sidecar_slot_state",
        "sidecar_backpressure_policy",
        "sidecar_slot_summary",
        "sidecar_event_envelope",
        "sidecar_outbound_message",
        "sidecar_health_payload",
        "dev_import_status",
        "dev_import_section_status",
        "dev_import_report",
        "git_pull_request",
        "git_pull_result",
        "mcp_oauth_status_response",
        "mcp_oauth_login_request",
        "mcp_oauth_login_response",
        "mcp_oauth_revoke_request",
        "mcp_oauth_error_body",
        "thread_card_pull_request",
    ] {
        read_tree(&base, &base.join(root), &mut files)?;
    }
    let mut fixtures = Vec::new();
    for (path, text) in files {
        let (root, file) = path
            .split_once('/')
            .ok_or_else(|| format!("invalid fixture path: {path}"))?;
        let name = file
            .strip_suffix(".json")
            .ok_or_else(|| format!("invalid fixture path: {path}"))?;
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
        fixtures.push(Fixture {
            root: root.into(),
            name: name.into(),
            value: value.clone(),
        });
        if root == "log_line" {
            let mut event = value.clone();
            for key in ["v", "seq", "at"] {
                event
                    .as_object_mut()
                    .ok_or("line is not an object")?
                    .remove(key);
            }
            fixtures.push(Fixture {
                root: "log_event".into(),
                name: name.into(),
                value: event,
            });
            if value["type"] == "item.completed" {
                let item = value["item"].clone();
                let mut body = item.clone();
                for key in [
                    "id",
                    "threadId",
                    "runId",
                    "providerThreadId",
                    "providerTurnId",
                    "nativeItemRef",
                    "parentItemId",
                    "ordinal",
                    "status",
                    "title",
                    "startedAt",
                    "completedAt",
                    "updatedAt",
                ] {
                    body.as_object_mut()
                        .ok_or("item is not an object")?
                        .remove(key);
                }
                fixtures.push(Fixture {
                    root: "turn_item".into(),
                    name: name.into(),
                    value: item,
                });
                fixtures.push(Fixture {
                    root: "turn_item_body".into(),
                    name: name.into(),
                    value: body,
                });
            }
            if value["type"] == "checkpoint" {
                for root in ["fold", "thread_card"] {
                    let key = if root == "fold" { "fold" } else { "card" };
                    fixtures.push(Fixture {
                        root: root.into(),
                        name: format!("checkpoint_{name}"),
                        value: value[key].clone(),
                    });
                }
            }
        }
    }
    fixtures.sort_by(|a, b| (&a.root, &a.name).cmp(&(&b.root, &b.name)));
    Ok(fixtures)
}

fn fixture_type(root: &str) -> String {
    root.split('_')
        .map(|part| match part {
            // Acronyms the generated type names keep in their own casing (McpOAuthLoginRequest).
            "oauth" => "OAuth".to_owned(),
            _ => {
                let mut c = part.chars();
                c.next()
                    .map(|first| first.to_ascii_uppercase().to_string() + c.as_str())
                    .unwrap_or_default()
            }
        })
        .collect()
}

/// Render named fixture constants with TypeScript compile-time wire shape checks.
pub fn render_fixture_module(fixtures: &[Fixture]) -> String {
    let mut roots = std::collections::BTreeSet::new();
    for fixture in fixtures {
        roots.insert(fixture_type(&fixture.root));
    }
    let mut out = String::from(HEADER);
    out.push_str(&format!(
        "import type {{ {} }} from \"../src/index.ts\";\n\n",
        roots.into_iter().collect::<Vec<_>>().join(", ")
    ));
    for fixture in fixtures {
        out.push_str(&format!(
            "export const {}__{} = {} satisfies {};\n\n",
            fixture.root,
            fixture.name,
            // Sorted: serde_json key order depends on workspace features (agent-client-protocol
            // enables preserve_order), and the committed module must not.
            serde_json::to_string_pretty(&sorted(fixture.value.clone())).expect("fixture JSON"),
            fixture_type(&fixture.root)
        ));
    }
    out
}

/// ts-rs leaves a space before line breaks it inserts for doc comments; generated files carry no
/// trailing whitespace (`git diff --check` stays clean).
fn trim_line_ends(text: &str) -> String {
    let mut out: String = text
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}
