//! Open a pull request from a branch already pushed from the thread's workspace.
use crate::{PullRequestSummary, ThreadId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// `pull_request.create` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestCreateMcpInput {
    #[schemars(
        length(min = 1, max = 256),
        regex(pattern = r"^[^\r\n\u0085\u2028\u2029]*\S[^\r\n\u0085\u2028\u2029]*$")
    )]
    pub title: String,
    #[schemars(length(min = 1, max = 256), regex(pattern = r"\S"))]
    pub client_request_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "ThreadId")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    /// Optional checkout directory inside the target thread's workspace or scratch directory.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 4096))]
    #[ts(optional)]
    pub cwd: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(max = 65536))]
    #[ts(optional)]
    pub body: Option<String>,
    /// Short branch name. Defaults to the checked-out branch.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 255))]
    #[ts(optional)]
    pub head: Option<String>,
    /// Short branch name. Defaults to the primary remote's tracking HEAD.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", length(min = 1, max = 255))]
    #[ts(optional)]
    pub base: Option<String>,
    /// Check the pushed head immediately before creation.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String", regex(pattern = "^[0-9a-fA-F]{40}$"))]
    #[ts(optional)]
    pub expected_head_sha: Option<String>,
    /// Open as a draft. Defaults to false.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub draft: Option<bool>,
    /// Link the new pull request to the thread. Defaults to true.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub link: Option<bool>,
}

/// `pull_request.create` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestCreateMcpResult {
    pub thread_id: ThreadId,
    pub pull_request: PullRequestSummary,
    pub url: String,
    pub linked: bool,
    /// Creation succeeded but linking failed. Repair with `pull_request.link` and the returned URL.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub link_error: Option<String>,
}
