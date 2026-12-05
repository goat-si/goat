//! PR checkout contracts adapted from v1 packages/contracts/src/git.ts:100-108,174-180,315-321.
use crate::{PullRequestRef, PullRequestState, ThreadId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum GitPreparePullRequestThreadMode {
    Local,
    Worktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum GitPullRequestReference {
    Text(String),
    Number(NonZeroU32),
    Ref(PullRequestRef),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitPreparePullRequestThreadArgs {
    pub cwd: String,
    pub reference: GitPullRequestReference,
    pub mode: GitPreparePullRequestThreadMode,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadId")]
    pub thread_id: Option<ThreadId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitResolvedPullRequest {
    pub number: NonZeroU32,
    pub title: String,
    pub url: String,
    pub base_branch: String,
    pub head_branch: String,
    pub state: PullRequestState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitPreparePullRequestThreadResult {
    pub pull_request: GitResolvedPullRequest,
    pub branch: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub worktree_path: Option<String>,
    pub is_on_pull_request_head: bool,
}
