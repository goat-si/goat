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
    Restack,
    Fold,
    Retarget,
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
    pub fn is_stack(self) -> bool {
        matches!(self, Self::Restack | Self::Fold | Self::Retarget)
    }

    /// These actions require an explicit target and a per-call grant.
    pub fn is_destructive(self) -> bool {
        self.is_stack() || matches!(self, Self::Merge | Self::Close)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Restack => "restack",
            Self::Fold => "fold",
            Self::Retarget => "retarget",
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
    /// Stack actions name both branches and the current child base explicitly.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 255))]
    #[ts(optional)]
    pub head_ref_name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 255))]
    #[ts(optional)]
    pub expected_base_ref_name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 255))]
    #[ts(optional)]
    pub parent_ref_name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "std::num::NonZeroU32")]
    #[ts(optional, type = "number")]
    pub parent_number: Option<std::num::NonZeroU32>,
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
    pub parent_head_sha: Option<String>,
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

/// Internal projection of the required stack arguments. Used by the planner and
/// checked again by the forge before it admits a write.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestStackAction {
    pub action: PullRequestMcpAction,
    pub head_sha: String,
    pub head_ref_name: String,
    pub expected_base_ref_name: String,
    pub parent_number: std::num::NonZeroU32,
    pub parent_head_sha: String,
    pub parent_ref_name: String,
}

impl PullRequestStackAction {
    pub fn valid_for(&self, child: std::num::NonZeroU32) -> bool {
        let valid_ref = |name: &str| {
            (1..=255).contains(&name.len())
                && !name.starts_with(['-', '/'])
                && !name.starts_with("refs/")
                && !name.ends_with('.')
                && !name.contains("..")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b))
                && name.split('/').all(|part| {
                    !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock")
                })
        };
        self.action.is_stack()
            && child != self.parent_number
            && [child, self.parent_number]
                .iter()
                .all(|n| n.get() <= i32::MAX as u32)
            && [&self.head_sha, &self.parent_head_sha].iter().all(|sha| {
                matches!(sha.len(), 40 | 64)
                    && sha.bytes().all(|b| b.is_ascii_hexdigit())
                    && !sha.bytes().all(|b| b == b'0')
            })
            && self.head_sha.len() == self.parent_head_sha.len()
            && !self.head_sha.eq_ignore_ascii_case(&self.parent_head_sha)
            && valid_ref(&self.head_ref_name)
            && valid_ref(&self.parent_ref_name)
            && valid_ref(&self.expected_base_ref_name)
            && self.head_ref_name != self.parent_ref_name
            && self.head_ref_name != self.expected_base_ref_name
            && (self.action == PullRequestMcpAction::Retarget)
                == (self.expected_base_ref_name != self.parent_ref_name)
    }
}
