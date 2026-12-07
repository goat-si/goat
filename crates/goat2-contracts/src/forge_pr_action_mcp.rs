//! `pull_request.action` MCP input and result: agents change a pull request's state through the
//! host's checked write path (`docs/design/forge-pr-action.md`). GOAT 1 split these over several
//! tools (`packages/v1/contracts/src/agentSurface/entries/pull_request_writes.ts` @ `916b5ccc1b2`).
use crate::forge_pr_write::{PullRequestMergeMethod, PullRequestReviewerKind};
use crate::{PullRequestRef, PullRequestSummary, ThreadId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One state change. `merge` needs the exact head and a named target; `approve`,
/// `request_changes` and `rerun_failed_checks` need the head; `request_changes` and `comment`
/// need a body. Field rules: `docs/design/forge-pr-action.md` "Contract".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestMcpAction {
    Merge,
    Approve,
    RequestChanges,
    Comment,
    RerunFailedChecks,
    Ready,
    Draft,
    Close,
    Reopen,
    AddLabels,
    RemoveLabels,
    RequestReviewers,
    RemoveReviewers,
}

impl PullRequestMcpAction {
    /// Merge and close change a pull request for good and ask for a per-call approval.
    pub fn is_destructive(self) -> bool {
        matches!(self, Self::Merge | Self::Close)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Approve => "approve",
            Self::RequestChanges => "request_changes",
            Self::Comment => "comment",
            Self::RerunFailedChecks => "rerun_failed_checks",
            Self::Ready => "ready",
            Self::Draft => "draft",
            Self::Close => "close",
            Self::Reopen => "reopen",
            Self::AddLabels => "add_labels",
            Self::RemoveLabels => "remove_labels",
            Self::RequestReviewers => "request_reviewers",
            Self::RemoveReviewers => "remove_reviewers",
        }
    }
}

/// A reviewer to request or withdraw. On GitHub `id` is a login or a team slug.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestMcpReviewer {
    #[schemars(length(min = 1, max = 256))]
    pub id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestReviewerKind")]
    #[ts(optional)]
    pub kind: Option<PullRequestReviewerKind>,
}

/// `pull_request.action` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestActionMcpInput {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "ThreadId")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 2048))]
    #[ts(optional)]
    pub url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 512))]
    #[ts(optional)]
    pub repository: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "std::num::NonZeroU32")]
    #[ts(optional, type = "number")]
    pub number: Option<std::num::NonZeroU32>,
    pub action: PullRequestMcpAction,
    /// Full 40- or 64-hex head from `pull_request.read`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(
        with = "String",
        regex(pattern = "^([0-9a-fA-F]{40}|[0-9a-fA-F]{64})$")
    )]
    #[ts(optional)]
    pub head_sha: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestMergeMethod")]
    #[ts(optional)]
    pub merge_method: Option<PullRequestMergeMethod>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 65536))]
    #[ts(optional)]
    pub body: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<String>", length(min = 1, max = 25))]
    #[ts(optional)]
    pub labels: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestMcpReviewer>", length(min = 1, max = 25))]
    #[ts(optional)]
    pub reviewers: Option<Vec<PullRequestMcpReviewer>>,
    #[schemars(length(min = 1, max = 256))]
    pub client_request_id: String,
}

/// The forge took the request. It does not prove the result (a merge can wait in a queue);
/// reconcile with `pull_request.read` or, for reviews, `pull_request.activity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestMcpActionStatus {
    Accepted,
}

/// `pull_request.action` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestActionMcpResult {
    pub thread_id: ThreadId,
    pub pull_request: PullRequestRef,
    pub action: PullRequestMcpAction,
    pub status: PullRequestMcpActionStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub head_sha: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestSummary")]
    #[ts(optional)]
    pub summary: Option<PullRequestSummary>,
}
