//! Git operation and publication contract types.

use super::*;

/// Explicit intent for Git writes that are not bound to a started thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitCwdOnlyIntent {
    LocalDraft,
    Project,
}

/// v1 `GitStackedAction` (`packages/contracts/src/git.ts:18-25` @ 916b5ccc1b2). Closed input enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitStackedAction {
    Commit,
    Push,
    CreatePr,
    CommitPush,
    CommitPushPr,
}

crate::open_enum! {
    /// v1 `GitBranchStepStatus` (`packages/contracts/src/git.ts:50` @ 916b5ccc1b2).
    pub enum GitBranchStepStatus {
        Created => "created",
        SkippedNotRequested => "skipped_not_requested",
    }
}

crate::open_enum! {
    /// v1 `GitCommitStepStatus` (`packages/contracts/src/git.ts:40-44` @ 916b5ccc1b2).
    pub enum GitCommitStepStatus {
        Created => "created",
        SkippedNoChanges => "skipped_no_changes",
        SkippedNotRequested => "skipped_not_requested",
    }
}

crate::open_enum! {
    /// v1 `GitPushStepStatus` (`packages/contracts/src/git.ts:45-49` @ 916b5ccc1b2).
    pub enum GitPushStepStatus {
        Pushed => "pushed",
        SkippedNotRequested => "skipped_not_requested",
        SkippedUpToDate => "skipped_up_to_date",
    }
}

crate::open_enum! {
    /// v1 `GitPrStepStatus` (`packages/contracts/src/git.ts:51` @ 916b5ccc1b2).
    pub enum GitPrStepStatus {
        Created => "created",
        OpenedExisting => "opened_existing",
        SkippedNotRequested => "skipped_not_requested",
    }
}

/// One changed file entry in `GitWorkingTreeStatus` (v1 `git.ts:227-233` @ 916b5ccc1b2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusFile {
    pub path: String,
    pub insertions: u32,
    pub deletions: u32,
}

/// Working-tree diff summary in `GitStatusResult` (v1 `git.ts:223-236` @ 916b5ccc1b2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitWorkingTreeStatus {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub root_path: Option<String>,
    pub files: Vec<GitStatusFile>,
    pub insertions: u32,
    pub deletions: u32,
}

/// Branch-vs-base diff totals in `GitStatusResult` (v1 `packages/contracts/src/git.ts:245-251`
/// @ `9a305e95e5b`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchChanges {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub base_ref: Option<String>,
    pub insertions: u32,
    pub deletions: u32,
}

/// Source-control provider derived from the repository's primary remote URL
/// (v1 `packages/contracts/src/sourceControl.ts:12-16` @ `9a305e95e5b`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceControlProviderInfo {
    pub kind: String,
    pub name: String,
    pub base_url: String,
}

/// Answer to `git_status` (v1 `VcsStatusResult`, `packages/contracts/src/git.ts:216-265` @ 916b5ccc1b2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusResult {
    pub is_repo: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "SourceControlProviderInfo")]
    #[ts(optional)]
    pub source_control_provider: Option<SourceControlProviderInfo>,
    pub has_primary_remote: bool,
    /// Primary repository and its confirmed parent, present only on explicit request.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "(String, Option<String>)")]
    #[ts(optional)]
    pub repository_parent: Option<(String, Option<String>)>,
    /// Local remote whose fetch URL matches the verified parent, if one exists.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub repository_parent_remote: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PendingRepositoryPublish")]
    pub publish_pending: Option<Box<PendingRepositoryPublish>>,
    pub is_default_ref: bool,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub ref_name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub upstream_ref: Option<String>,
    pub has_upstream: bool,
    pub ahead_count: u32,
    pub behind_count: u32,
    pub ahead_of_default_count: u32,
    pub has_working_tree_changes: bool,
    pub working_tree: GitWorkingTreeStatus,
    /// On-demand GitHub PR templates as `[path, body]` pairs from the requested base tree.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<[String; 2]>")]
    #[ts(optional)]
    pub pr_templates: Option<Vec<[String; 2]>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "GitBranchChanges")]
    #[ts(optional)]
    pub branch_changes: Option<GitBranchChanges>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<PullRequestSummary>")]
    pub pr: Option<PullRequestSummary>,
}

/// A publish that may be resumed without creating another remote repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingRepositoryPublish {
    pub repository: String,
    pub expected_account: String,
    pub visibility: PublishVisibility,
    pub remote_name: String,
    pub protocol: PublishProtocol,
    pub stage: PendingPublishStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PendingPublishStage {
    Prepared,
    Creating,
    Created,
    RemoteAdded,
}

/// Branch step outcome of `git_run_action` (v1 `git.ts:316-319`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchStep {
    pub status: GitBranchStepStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub name: Option<String>,
}

/// Commit step outcome of `git_run_action` (v1 `git.ts:320-324`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitStep {
    pub status: GitCommitStepStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub commit_sha: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub subject: Option<String>,
}

/// Push step outcome of `git_run_action` (v1 `git.ts:325-330`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitPushStep {
    pub status: GitPushStepStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub branch: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub upstream_branch: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub set_upstream: Option<bool>,
}

/// Pull request step outcome of `git_run_action` (v1 `git.ts:331-338`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitPrStep {
    pub status: GitPrStepStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "NonZeroU32")]
    #[ts(optional)]
    pub number: Option<NonZeroU32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub base_branch: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub head_branch: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestSummary")]
    #[ts(optional)]
    pub summary: Option<PullRequestSummary>,
}

/// Answer to `git_run_action` (v1 `GitRunStackedActionResult`, `git.ts:314-341` @ 916b5ccc1b2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitActionResult {
    pub action: GitStackedAction,
    pub branch: GitBranchStep,
    pub commit: GitCommitStep,
    pub push: GitPushStep,
    pub pr: GitPrStep,
}

/// Phase of a stacked Git action (v1 `GitActionProgressPhase`, `packages/contracts/src/git.ts:27` @ 9a305e95e5b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitActionProgressPhase {
    Branch,
    Commit,
    Push,
    Pr,
}

/// Output stream for hook progress lines (v1 `GitActionProgressStream`, `packages/contracts/src/git.ts:28` @ 9a305e95e5b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitActionProgressStream {
    Stdout,
    Stderr,
}

/// Live progress event streamed while `git_run_action` is running
/// (v1 `GitActionProgressEvent`, `packages/contracts/src/git.ts:460-490` @ 9a305e95e5b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum GitActionProgressEvent {
    ActionStarted {
        phases: Vec<GitActionProgressPhase>,
    },
    PhaseStarted {
        phase: GitActionProgressPhase,
        label: String,
    },
    HookStarted {
        hook_name: String,
    },
    HookOutput {
        #[serde(deserialize_with = "crate::serde_util::required_nullable")]
        #[schemars(with = "crate::serde_util::Nullable<String>")]
        hook_name: Option<String>,
        stream: GitActionProgressStream,
        text: String,
    },
    HookFinished {
        hook_name: String,
        #[serde(deserialize_with = "crate::serde_util::required_nullable")]
        #[schemars(with = "crate::serde_util::Nullable<i32>")]
        exit_code: Option<i32>,
        #[serde(deserialize_with = "crate::serde_util::required_nullable")]
        #[schemars(with = "crate::serde_util::Nullable<u32>")]
        duration_ms: Option<u32>,
    },
}

/// What triggered a `HostFrame::VcsStatusChanged` emission (v1 `VcsStatusStreamEvent.type`,
/// `packages/contracts/src/git.ts:281-297` @ 9a305e95e5b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VcsStatusUpdateKind {
    Snapshot,
    Local,
    Remote,
}

/// Answer to `git_create_branch` (v1 `VcsCreateRefResult`, `packages/contracts/src/git.ts:196-199`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCreateBranchResult {
    pub branch: String,
    pub checked_out: bool,
    pub commit_sha: String,
}

/// Answer to `git_checkout_branch` (v1 `VcsSwitchRefResult`, `packages/contracts/src/git.ts:324-327`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitCheckoutBranchResult {
    pub branch: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub upstream_ref: Option<String>,
    pub commit_sha: String,
}

/// Answer to `git_init`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitInitResult {
    pub cwd: String,
}

/// Largest patch `git_apply_patch` accepts, in bytes.
pub const GIT_APPLY_PATCH_MAX_BYTES: usize = 1_048_576;

/// What `git_apply_patch` does with its patch (the Changes panel's hunk actions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitApplyPatchAction {
    /// Add the change to the index (`git apply --cached`).
    Stage,
    /// Take the change out of the index (`git apply --cached --reverse`).
    Unstage,
    /// Take the change out of the working tree (`git apply --reverse`).
    Revert,
    /// Put a reverted change back into the working tree (`git apply`): the Undo of `revert`.
    Reapply,
}

/// Answer to `git_apply_patch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitApplyPatchResult {
    pub action: GitApplyPatchAction,
    /// Repository-relative paths the patch touched.
    pub files: Vec<String>,
}

/// Repository created by a publish operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishVisibility {
    Private,
    Public,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishProtocol {
    Auto,
    Ssh,
    Https,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishStatus {
    Pushed,
    RemoteAdded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublishedRepository {
    pub provider: String,
    pub name_with_owner: String,
    pub url: String,
    pub ssh_url: String,
}

/// Answer to `publish_repository`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublishRepositoryResult {
    pub repository: PublishedRepository,
    pub remote_name: String,
    pub remote_url: String,
    pub branch: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub upstream_branch: Option<String>,
    pub status: PublishStatus,
}

/// Answer to `git_delete_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitDeleteBranchResult {
    pub branch: String,
    pub forced: bool,
    pub deleted_sha: String,
}
