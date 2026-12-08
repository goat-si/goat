//! PR write contracts adapted from GOAT v1 `packages/contracts/src/pullRequest.ts:58-81,252-336,838-969`.
use crate::forge_pr::{PullRequestDiffSide, PullRequestReactionContent};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// v1 `packages/contracts/src/pullRequest.ts:873`: comment-update kinds exclude reviews.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PullRequestCommentUpdateKind {
    IssueComment,
    ReviewComment,
    DeleteIssueComment,
    DeleteReviewComment,
}

fn optional_true<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<bool>, D::Error> {
    let value = bool::deserialize(deserializer)?;
    if value {
        Ok(Some(true))
    } else {
        Err(serde::de::Error::custom("expected true"))
    }
}

fn true_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    serde_json::json!({"const": true})
        .try_into()
        .expect("valid schema")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestReviewCapabilities {
    pub inline_comment: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub range_comment: Option<bool>,
    pub reply: bool,
    pub resolve: bool,
    pub verdicts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestReviewerCapabilities {
    pub request: bool,
    pub list_candidates: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub search_candidates: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestEditCapabilities {
    pub change_request: bool,
    pub comment: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub maintainer_edits: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestCapabilities {
    pub diff: bool,
    pub comment: bool,
    pub actions: Vec<String>,
    pub merge_methods: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<String>")]
    #[ts(optional)]
    pub expected_head_merge_methods: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub delete_branch: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub delete_comment: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<String>")]
    #[ts(optional)]
    pub update_methods: Option<Vec<String>>,
    pub search: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub reactions: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub viewed_files: Option<String>,
    pub review: PullRequestReviewCapabilities,
    pub reviewers: PullRequestReviewerCapabilities,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestEditCapabilities")]
    #[ts(optional)]
    pub edit: Option<PullRequestEditCapabilities>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub stacks: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub stack_actions: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub labels: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub mentions: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<String>")]
    #[ts(optional)]
    pub reference_sigils: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub checks_always_report: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub withheld_file_diff: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub assignees: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub workflow_runs: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub milestone: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestViewerPermissions {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub stack_rebase: Option<bool>,
    pub actions: Vec<String>,
    pub comment: bool,
    pub resolve: bool,
    pub verdicts: Vec<String>,
    pub request_reviewers: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<String>")]
    #[ts(optional)]
    pub update_methods: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub labels: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub edit_change_request: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub maintainer_edits: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub assignees: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub milestone: Option<bool>,
}

/// Capability data is fetched separately until host frame wiring lands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestPermissionsResult {
    pub capabilities: PullRequestCapabilities,
    pub viewer_permissions: PullRequestViewerPermissions,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub account_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub auto_merge_enabled: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestMergeMethod")]
    #[ts(optional)]
    pub auto_merge_method: Option<PullRequestMergeMethod>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "u32")]
    #[ts(optional)]
    pub workflow_approvals_required: Option<u32>,
}

/// v1 `PullRequestCommentInput` (`pullRequest.ts:855`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestCommentInput {
    pub project_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub host: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub expected_account_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub allow_stale: Option<bool>,
    pub repository: String,
    pub number: std::num::NonZeroU32,
    pub body: String,
}

macro_rules! write_input {
    ($name:ident { $($(#[$attr:meta])* $field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub struct $name {
            pub project_id: String,
            #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
            #[schemars(with = "String")] #[ts(optional)]
            pub host: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
            #[schemars(with = "String")] #[ts(optional)]
            pub expected_account_id: Option<String>,
            #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
            #[schemars(with = "bool")] #[ts(optional)]
            pub allow_stale: Option<bool>,
            pub repository: String,
            pub number: std::num::NonZeroU32,
            $( $(#[$attr])* pub $field: $ty, )*
        }
    };
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PullRequestAction {
    Merge,
    Ready,
    Draft,
    Close,
    Reopen,
    DeleteBranch,
    UpdateBranch,
    EnableAutoMerge,
    DisableAutoMerge,
    Revert,
    ApproveWorkflows,
    /// Re-run the failed jobs of the failed check runs on the pull request's head (GitHub Actions).
    RerunFailedChecks,
    CancelWorkflowRun,
    DispatchWorkflow,
    DismissReview,
    RerunAllChecks,
    EnqueueMergeQueue,
    DequeueMergeQueue,
    ApproveDeployment,
    RejectDeployment,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PullRequestMergeMethod {
    Merge,
    Squash,
    Rebase,
    FastForward,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PullRequestUpdateMethod {
    Merge,
    Rebase,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PullRequestReviewVerdict {
    Comment,
    Approve,
    RequestChanges,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestStackHead {
    pub number: std::num::NonZeroU32,
    pub head_sha: String,
}

write_input!(PullRequestActionInput {
    action: PullRequestAction,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] head_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "PullRequestMergeMethod")] #[ts(optional)] merge_method: Option<PullRequestMergeMethod>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "PullRequestUpdateMethod")] #[ts(optional)] update_method: Option<PullRequestUpdateMethod>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "std::num::NonZeroU32")] #[ts(optional)] stack_number: Option<std::num::NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "Vec<PullRequestStackHead>")] #[ts(optional)] expected_stack_heads: Option<Vec<PullRequestStackHead>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "optional_true")] #[schemars(schema_with = "true_schema")] #[ts(optional, type = "true")] reply_with_summary: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "u64")] #[ts(optional, type = "number")] run_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "u64")] #[ts(optional, type = "number")] workflow_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "std::collections::BTreeMap<String, String>")] #[ts(optional)] workflow_inputs: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] review_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "Vec<u64>")] #[ts(optional, type = "number[]")] environment_ids: Option<Vec<u64>>,
});
write_input!(PullRequestUpdateInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "bool")] #[ts(optional)] maintainer_can_modify: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] base_ref_name: Option<String>,
});
write_input!(PullRequestThreadReplyInput {
    thread_id: String,
    body: String
});
write_input!(PullRequestThreadResolutionInput {
    thread_id: String,
    resolved: bool
});
write_input!(PullRequestReviewerCandidatesInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] query: Option<String>,
});
write_input!(PullRequestLabelChangeInput { labels: Vec<String>, applied: bool });
write_input!(PullRequestAssigneeCandidatesInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] query: Option<String>,
});
write_input!(PullRequestAssigneeChangeInput { assignees: Vec<String>, assigned: bool });
write_input!(PullRequestMilestoneCandidatesInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] query: Option<String>,
});
write_input!(PullRequestMilestoneChangeInput {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<std::num::NonZeroU32>")]
    milestone: Option<std::num::NonZeroU32>,
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PullRequestReviewPosition {
    Added {
        new_line: std::num::NonZeroU32,
    },
    Deleted {
        old_line: std::num::NonZeroU32,
    },
    Context {
        old_line: std::num::NonZeroU32,
        new_line: std::num::NonZeroU32,
        side: PullRequestDiffSide,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestReviewCommentDraft {
    pub path: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub old_path: Option<String>,
    pub position: PullRequestReviewPosition,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestReviewPosition")]
    #[ts(optional)]
    pub start_position: Option<PullRequestReviewPosition>,
    pub body: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestReviewRevision {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub base_sha: Option<String>,
    pub head_sha: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestReviewerKind {
    User,
    Team,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestReviewerRequest {
    pub id: String,
    pub kind: PullRequestReviewerKind,
}

write_input!(PullRequestCommentUpdateInput {
    comment_id: String,
    kind: PullRequestCommentUpdateKind,
    body: String
});
write_input!(PullRequestSubmitReviewInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] expected_head_sha: Option<String>,
    verdict: PullRequestReviewVerdict, body: String, comments: Vec<PullRequestReviewCommentDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "PullRequestReviewRevision")] #[ts(optional)] revision: Option<PullRequestReviewRevision>,
});
write_input!(PullRequestFileViewedInput {
    path: String,
    viewed: bool
});
write_input!(PullRequestReactionInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] subject_id: Option<String>,
    content: PullRequestReactionContent, reacted: bool,
});
write_input!(PullRequestReviewerRequestInput { reviewers: Vec<PullRequestReviewerRequest>, requested: bool });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestReviewerCandidate {
    pub id: String,
    pub kind: PullRequestReviewerKind,
    pub is_requested: bool,
    pub login: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub name: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub avatar_url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub is_bot: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestReviewerCandidateList {
    pub candidates: Vec<PullRequestReviewerCandidate>,
    pub truncated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestLabelCandidate {
    pub name: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub color: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub description: Option<String>,
    pub is_applied: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestLabelCandidateList {
    pub candidates: Vec<PullRequestLabelCandidate>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestAssigneeCandidate {
    pub id: String,
    pub login: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub name: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub avatar_url: Option<String>,
    pub is_assigned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestAssigneeCandidateList {
    pub candidates: Vec<PullRequestAssigneeCandidate>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestMilestoneCandidate {
    pub number: std::num::NonZeroU32,
    pub title: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub description: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub due_on: Option<String>,
    pub is_current: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestMilestoneCandidateList {
    pub candidates: Vec<PullRequestMilestoneCandidate>,
    pub truncated: bool,
}
