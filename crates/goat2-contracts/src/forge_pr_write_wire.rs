//! PR write wire payloads, adapted from v1 packages/contracts/src/pullRequest.ts:838-969.
use crate::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
fn optional_true<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    if bool::deserialize(d)? {
        Ok(Some(true))
    } else {
        Err(serde::de::Error::custom("expected true"))
    }
}
fn true_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    serde_json::json!({"const":true})
        .try_into()
        .expect("valid schema")
}
macro_rules! payload {
 ($name:ident { $($(#[$attr:meta])* $field:ident : $ty:ty),* $(,)? }) => {
 #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
 #[serde(rename_all="camelCase", deny_unknown_fields)]
 pub struct $name {
 #[serde(default, skip_serializing_if="Option::is_none", deserialize_with="crate::serde_util::present_nonnull")]
 #[schemars(with="String")] #[ts(optional)] pub expected_account_id: Option<String>,
 $( $(#[$attr])* pub $field: $ty, )*
 }
 };
}
payload!(PullRequestActionWireInput {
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
payload!(PullRequestUpdateWireInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "bool")] #[ts(optional)] maintainer_can_modify: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] base_ref_name: Option<String>,
});
payload!(PullRequestCommentWireInput { body: String });
payload!(PullRequestCommentUpdateWireInput {
    comment_id: String,
    kind: PullRequestCommentUpdateKind,
    body: String
});
payload!(PullRequestSubmitReviewWireInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] expected_head_sha: Option<String>,
    verdict: PullRequestReviewVerdict, body: String, comments: Vec<PullRequestReviewCommentDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "PullRequestReviewRevision")] #[ts(optional)] revision: Option<PullRequestReviewRevision>,
});
payload!(PullRequestThreadReplyWireInput {
    thread_id: String,
    body: String
});
payload!(PullRequestThreadResolutionWireInput {
    thread_id: String,
    resolved: bool
});
payload!(PullRequestFileViewedWireInput {
    path: String,
    viewed: bool
});
payload!(PullRequestReactionWireInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] subject_id: Option<String>,
    content: PullRequestReactionContent, reacted: bool,
});
payload!(PullRequestReviewerRequestWireInput { reviewers: Vec<PullRequestReviewerRequest>, requested: bool });
payload!(PullRequestLabelChangeWireInput { labels: Vec<String>, applied: bool });
payload!(PullRequestReviewerCandidatesWireInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] query: Option<String>,
});
payload!(PullRequestLabelCandidatesWireInput {});
payload!(PullRequestAssigneeCandidatesWireInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] query: Option<String>,
});
payload!(PullRequestAssigneeChangeWireInput { assignees: Vec<String>, assigned: bool });
payload!(PullRequestMilestoneCandidatesWireInput {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")] #[schemars(with = "String")] #[ts(optional)] query: Option<String>,
});
payload!(PullRequestMilestoneChangeWireInput {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<std::num::NonZeroU32>")]
    milestone: Option<std::num::NonZeroU32>,
});
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestActionResult {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "crate::PullRequestSummary")]
    #[ts(optional)]
    pub summary: Option<crate::PullRequestSummary>,
}
