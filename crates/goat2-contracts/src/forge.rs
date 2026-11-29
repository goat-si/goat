//! Pull request summary for the PR chip, tab and list (Part 3, lane P3-G).
//!
//! Source: GOAT v1 @ 916b5ccc1b2: `packages/contracts/src/pullRequest.ts:20-56,87-93` (state,
//! review decision, checks, mergeability, actor) and `packages/contracts/src/threadPullRequest.ts:20-82`
//! (`ThreadLinkedPullRequest`, `ThreadPullRequestSnapshot`, `ThreadPullRequestKey`), and
//! `apps/web/src/rightPanelStore.ts:34` (`PullRequestDetailTab`). The summary joins v1's key, link
//! and snapshot; v1 `projectId` is not carried (GOAT 2 projects come later).

use std::num::NonZeroU32;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

crate::open_enum! {
    /// v1 `PullRequestState`.
    pub enum PullRequestState {
    Open => "open",
    Closed => "closed",
    Merged => "merged",
    }
}

crate::open_enum! {
    /// v1 `PullRequestReviewDecision`.
    pub enum PullRequestReviewDecision {
    Approved => "approved",
    ChangesRequested => "changes-requested",
    ReviewRequired => "review-required",
    }
}

crate::open_enum! {
    /// v1 `PullRequestChecksState`.
    pub enum PullRequestChecksState {
    Passing => "passing",
    Failing => "failing",
    Pending => "pending",
    }
}

crate::open_enum! {
    /// v1 `PullRequestMergeability`.
    pub enum PullRequestMergeability {
    Mergeable => "mergeable",
    Conflicting => "conflicting",
    KnownUnknown => "unknown",
    }
}

crate::open_enum! {
    /// v1 `PullRequestDetailTab`: the PR tab's sections.
    pub enum PullRequestDetailTab {
    Summary => "summary",
    Guide => "guide",
    Timeline => "timeline",
    Code => "code",
    }
}

/// v1 `PullRequestActor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestActor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub is_bot: Option<bool>,
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
}

/// One pull request as the chip, tab header and list show it: v1 `ThreadPullRequestKey` + url +
/// `ThreadPullRequestSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestSummary {
    /// The forge host, e.g. `github.com`.
    pub host: String,
    /// `owner/name`.
    pub repository: String,
    pub number: NonZeroU32,
    pub url: String,
    pub state: PullRequestState,
    pub title: String,
    pub head_branch: String,
    pub base_branch: String,
    pub is_draft: bool,
    pub updated_at: Option<String>,
    pub synced_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub author: Option<PullRequestActor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub additions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub deletions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub changed_files: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review_decision: Option<PullRequestReviewDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub checks_state: Option<PullRequestChecksState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mergeability: Option<PullRequestMergeability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rebase_required: Option<bool>,
}
