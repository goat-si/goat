//! Start mode, machine new-thread options, stop-held-turn outcome, storage measurement,
//! handoff take-over, command errors, phone push targets and PR workflow/deployment/viewed-file payloads.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ServerProviderEntry;
use crate::ids::RequestId;

/// The applied Hub identity the person selected. The destination checks the bot and
/// readiness against its own roster. Counters stay lossless on JavaScript clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedPoolOwner {
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub cluster_id: String,
    #[serde(with = "crate::pool_owner::counter")]
    #[ts(type = "string")]
    #[schemars(with = "String", regex(pattern = r"^[1-9][0-9]{0,19}$"))]
    pub generation: u64,
    #[serde(with = "crate::pool_owner::counter")]
    #[ts(type = "string")]
    #[schemars(with = "String", regex(pattern = r"^[1-9][0-9]{0,19}$"))]
    pub roster_revision: u64,
    #[serde(
        deserialize_with = "crate::machine::read_id",
        serialize_with = "crate::machine::write_id"
    )]
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
    )]
    pub node_id: String,
}

/// `start_thread.mode`: whether the starter waits for the thread's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartMode {
    Async,
    Wait,
}

/// `command_result.value`: ids the command created or touched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineNewThreadOptions {
    pub projects: Vec<crate::Project>,
    pub providers: Vec<ServerProviderEntry>,
    /// Projects whose folders are inside a Git working tree.
    pub worktree_project_ids: Vec<crate::ProjectId>,
    /// The machine takes a person's Add project (browse, open or create a folder) from another
    /// machine (lane RP). Set by the host that asked, from the machine's own
    /// `ui_remote_panels.add_project/1` in its hello; omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub add_project: bool,
    /// The machine prepares a pull request checkout in a new worktree of its own for a person on
    /// another machine. Set by the host that asked, from the machine's own capability; omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub pr_worktree_checkout: bool,
    /// The target peer accepts PR template reads and creation fields.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub pr_templates: bool,
    /// The target peer accepts on-demand repository parent reads.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub repository_parent: bool,
    /// The target peer supports creating a PR in a verified fork parent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub create_pr_fork: bool,
}

/// Outcome of `stop_held_turn` (GOAT 1 `OrchestrationV2StopHeldTurnResult.outcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StopHeldTurnOutcome {
    Stopped,
    Stopping,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StorageMeasurementStatus {
    Complete,
    Partial,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageMeasurement {
    pub status: StorageMeasurementStatus,
    pub categories: std::collections::BTreeMap<String, u64>,
    pub threads: std::collections::BTreeMap<String, u64>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u64>")]
    pub total_bytes: Option<u64>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u64>")]
    pub recoverable_bytes: Option<u64>,
}

/// Largest `minIdleDays` a `compact_storage` request may name (ten years).
pub const STORAGE_COMPACT_MAX_IDLE_DAYS: u32 = 3650;

/// Totals of one `compact_storage` pass over this host's idle threads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StorageCompaction {
    /// Only counted: nothing was changed.
    pub dry_run: bool,
    /// Idle threads when the pass started.
    pub candidates: u64,
    /// Threads the pass made cold (sealed history, packed tool output, or found nothing left to do).
    pub threads_compacted: u64,
    /// Threads left as they were for a reason (a run started meanwhile, too much to pack at once).
    pub threads_skipped: u64,
    /// Threads whose files could not be read or written; they are left as they were.
    pub threads_failed: u64,
    /// Idle threads the pass did not reach before its time or thread limit.
    pub remaining: u64,
    /// Bytes of the compacted threads' history files before and after.
    pub log_bytes_before: u64,
    pub log_bytes_after: u64,
    /// Tool output files newly packed, and their bytes before compression.
    pub blobs_packed: u64,
    pub blob_bytes_packed: u64,
    /// Loose tool output files removed because their pack holds them, and their bytes.
    pub loose_files_removed: u64,
    pub loose_bytes_removed: u64,
    /// Size of the compacted threads' packs afterwards.
    pub pack_bytes: u64,
    /// Only for a request with "buildOutputs": what that pass did; the thread totals stay 0.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "BuildOutputCleanup")]
    pub build_outputs: Option<Box<BuildOutputCleanup>>,
}

/// Most rows [BuildOutputCleanup] names.
pub const BUILD_OUTPUT_ROWS_MAX: usize = 200;

/// One pass over the debug output build tools made in this host's idle worktrees.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BuildOutputCleanup {
    /// Outputs the pass removed, or would remove in a dry run.
    pub removed: u64,
    /// Bytes that freed, or would free: files a compiler cache or another folder also has do not count.
    pub bytes_freed: u64,
    /// Outputs that stayed.
    pub kept: u64,
    /// Outputs due that the pass had no time for.
    pub remaining: u64,
    /// The largest first.
    pub rows: Vec<BuildOutputRow>,
    /// There were more outputs than rows.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BuildOutputRow {
    pub path: String,
    /// Removed, or to be removed in a dry run.
    pub removed: bool,
    /// Null when it was not measured in time.
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u64>")]
    pub bytes: Option<u64>,
    pub reason: String,
}

/// Result of `handoff_take_over` once active agent control on the thread has yielded to the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffTakeOverResult {
    pub request_id: RequestId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::HandoffTarget")]
    pub target: Option<crate::HandoffTarget>,
    pub taken_over: bool,
}

/// Failure class, v1 `AgentSurfaceErrorCode` (`agentSurface/envelope.ts`). The domain cause goes in
/// [CommandError::reason].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentSurfaceErrorCode {
    InvalidRequest,
    Unauthenticated,
    PermissionDenied,
    NotFound,
    Conflict,
    Unavailable,
    Timeout,
    Expired,
    Cancelled,
    Internal,
    ResourceExhausted,
    FailedPrecondition,
    UnknownOutcome,
}

/// `command_result.error`, the v1 `AgentSurfaceError` shape.
///
/// Reasons the host uses (code / reason), as `goat2-host` `api/commands.rs` `Reason::code` maps them:
/// - `not_found` / `thread_not_found`, `request_not_found`, `bot_not_found`, `attachment_not_found`
///   (`create_asset_url`), `attachment_not_uploaded` (an attachment id with no finished upload,
///   C5-36), `provider_not_found`;
/// - `permission_denied` / `not_allowed`;
/// - `failed_precondition` / `steer_refused` (a steer refused at admission, nothing sent),
///   `restart_required`, `driver_unavailable`;
/// - `conflict` / `idempotency_conflict` (same `clientRequestId`, different arguments), `not_queued` (the
///   input left the queue, or `reorder_queued` did not list exactly the queued inputs), `stale_run` (the
///   thread received another run before settlement, v1 Orchestrator.ts:2801-2806), and `notes_changed`
///   (stale notes revision; planned, not sent yet), `instance_exists` (`set_provider_instance` with
///   `createOnly` and an id that is taken);
/// - `resource_exhausted` / `child_budget`;
/// - `invalid_request` / `invalid_request`, `invalid_params` (an argument outside the values this
///   build takes, e.g. a `send_input` `mode` it does not know: answered on the frame's `reqId`,
///   nothing written), `payload_too_large`;
/// - `resource_exhausted` / `payload_too_large`: the answer would have been over
///   [crate::limits::HOST_FRAME_MAX_BYTES] (C5-28), so it was not sent; the same request gets
///   the same answer, so narrow it;
/// - `unavailable` / `not_available` (the command's host module has not landed yet);
/// - `unknown_outcome` / `unknown_outcome`;
/// - `internal` / `internal`.
///
/// `workspace_read_file` and `workspace_write_file` refuse with a v1
/// `ProjectFileFailure` tag as `reason` (project.ts:482-491 @ 916b5ccc1b2; an open domain, so a
/// newer host may add tags), as `goat2-host` `files/file_io.rs` `FileFailure` maps them:
/// `permission_denied` / `workspace_path_outside_root`, `resolved_path_outside_root`;
/// `failed_precondition` / `path_not_file`, `binary_file`, `unsupported_text_format`;
/// `conflict` / `changed_on_disk`; `not_found` / `deleted_on_disk`; `internal` / `operation_failed`.
/// Messages never include the path or contents.
/// `workspace_asset_url` is not served yet: once its `clientRequestId` is reserved it is answered
/// `unavailable` / `not_available`; a reservation that fails (for example `conflict` /
/// `idempotency_conflict`) is answered with that reservation error instead.
///
/// `workspace_list_entries` refuses with the listing's own reasons (`files/paths.rs` `FilesError`):
/// `invalid_request` / `invalid_request` (root not absolute); `not_found` / `workspace_root_not_found`;
/// `failed_precondition` / `workspace_root_not_directory`; `internal` / `workspace_root_stat_failed`;
/// `not_found` / `directory_list_failed` (the folder is gone) or `failed_precondition` /
/// `directory_list_failed` (a path outside the workspace or inside `.git`, not a folder, or a folder
/// that could not be read).
///
/// The project frames (`create_project`, `update_project`, `delete_project`,
/// `open_project_folder`) refuse with the reasons listed on `create_project`: `project_not_found`,
/// `project_conflict`, `project_not_empty`, `project_invalid` and `project_operation`. A workspace
/// root that does not exist answers `not_found` / `workspace_root_not_found` (the same reason as
/// `workspace_list_entries`), so a caller can offer to create the folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommandError {
    pub code: AgentSurfaceErrorCode,
    /// The domain's own code, unchanged.
    pub reason: String,
    pub message: String,
    /// True only when repeating the command cannot duplicate an effect.
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub details: Option<serde_json::Value>,
}

/// Push relay registration target advertised to paired phones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PhonePushTarget {
    pub base_url: String,
    pub account_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct PullRequestCheckLog {
    pub log: Option<String>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowRun {
    #[ts(type = "number")]
    pub id: u64,
    pub name: String,
    pub run_number: u32,
    pub attempt: u32,
    pub status: String,
    pub conclusion: Option<String>,
    pub event: String,
    pub started_at: Option<String>,
    pub updated_at: Option<String>,
    pub url: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowJob {
    #[ts(type = "number")]
    pub id: u64,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "lowercase")]
pub enum WorkflowDispatchInputKind {
    String,
    Boolean,
    Choice,
    Number,
    Environment,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowDispatchInput {
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: WorkflowDispatchInputKind,
    pub required: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub default_value: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<String>")]
    #[ts(optional)]
    pub options: Option<Vec<String>>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct DispatchWorkflow {
    #[ts(type = "number")]
    pub id: u64,
    pub name: String,
    pub inputs: Vec<WorkflowDispatchInput>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct PullRequestWorkflowRuns {
    pub runs: Vec<WorkflowRun>,
    pub jobs: Vec<WorkflowJob>,
    pub truncated: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<DispatchWorkflow>")]
    #[ts(optional)]
    pub workflows: Option<Vec<DispatchWorkflow>>,
    /// The build artifacts of the pull request's runs, when the read asked for them.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestArtifact>")]
    #[ts(optional)]
    pub artifacts: Option<Vec<PullRequestArtifact>>,
    /// The contents of the one artifact the read named.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestArtifactView")]
    #[ts(optional)]
    pub artifact: Option<Box<PullRequestArtifactView>>,
}

/// Which build artifacts a `pull_request_workflow_runs` read is about: all of the pull request's
/// (empty), one archive's contents (`artifactId`), or one text file in it (`entry` as well).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestArtifactQuery {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "u64", range(min = 1))]
    #[ts(optional, type = "number")]
    pub artifact_id: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 1024))]
    #[ts(optional)]
    pub entry: Option<String>,
}

impl PullRequestArtifactQuery {
    pub fn is_valid(&self) -> bool {
        self.artifact_id
            .is_none_or(|id| (1..=crate::limits::MAX_SAFE_WIRE_INTEGER).contains(&id))
            && self
                .entry
                .as_ref()
                .is_none_or(|entry| self.artifact_id.is_some() && (1..=1024).contains(&entry.len()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestArtifact {
    #[ts(type = "number")]
    pub id: u64,
    #[ts(type = "number")]
    pub run_id: u64,
    pub name: String,
    /// The size of the archive.
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub expired: bool,
    pub created_at: Option<String>,
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestArtifactEntry {
    pub path: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub is_directory: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestArtifactText {
    pub path: String,
    /// With known secret patterns masked.
    pub text: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestArtifactView {
    pub artifact: PullRequestArtifact,
    pub entries: Vec<PullRequestArtifactEntry>,
    /// All entries of the archive, also those `entries` leaves out.
    pub entry_count: u32,
    pub truncated: bool,
    pub text: Option<PullRequestArtifactText>,
    /// Why the archive or the named entry is not shown.
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDeployment {
    #[ts(type = "number")]
    pub id: u64,
    pub environment: String,
    pub state: Option<String>,
    pub environment_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct DeploymentEnvironment {
    #[ts(type = "number")]
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingDeploymentReview {
    #[ts(type = "number")]
    pub run_id: u64,
    pub environments: Vec<DeploymentEnvironment>,
    pub can_approve: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestDeployments {
    pub head_sha: String,
    pub deployments: Vec<PullRequestDeployment>,
    pub pending_reviews: Vec<PendingDeploymentReview>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct PullRequestViewedFiles {
    pub files: Vec<PullRequestViewedFile>,
    pub truncated: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct PullRequestViewedFile {
    pub path: String,
    pub state: PullRequestViewedState,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestViewedState {
    Viewed,
    Unviewed,
    Dismissed,
}
