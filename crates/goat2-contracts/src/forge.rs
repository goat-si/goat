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

crate::open_enum! {
    /// Status of a pull request check.
    pub enum PullRequestCheckStatus {
        Pending => "pending", ActionRequired => "action-required", Success => "success",
        Failure => "failure", Skipped => "skipped", Neutral => "neutral", Cancelled => "cancelled",
    }
}
crate::open_enum! {
    /// Availability of a forge provider executable.
    pub enum ForgeDiscoveryStatus { Available => "available", Missing => "missing", }
}
crate::open_enum! {
    /// Authentication status reported by a forge provider.
    pub enum ForgeAuthStatus { Authenticated => "authenticated", Unauthenticated => "unauthenticated", KnownUnknown => "unknown", }
}

/// Public identity; the host resolves the working directory from an authorized project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestRef {
    pub host: String,
    pub repository: String,
    pub number: NonZeroU32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestDetail {
    pub summary: PullRequestSummary,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub body: Option<String>,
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
    #[schemars(with = "Vec<PullRequestActor>")]
    #[ts(optional)]
    pub reviewers: Option<Vec<PullRequestActor>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestCheck>")]
    #[ts(optional)]
    pub checks: Option<Vec<PullRequestCheck>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "MergeCapabilities")]
    #[ts(optional)]
    pub merge_capabilities: Option<MergeCapabilities>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestCheck {
    pub name: String,
    pub status: PullRequestCheckStatus,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub description: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub required: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub placeholder: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MergeCapabilities {
    pub merge: bool,
    pub squash: bool,
    pub rebase: bool,
    #[serde(
        rename = "fast-forward",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional, rename = "fast-forward")]
    pub fast_forward: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ForgeProviderStatus {
    pub kind: String,
    pub label: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub executable: Option<String>,
    pub status: ForgeDiscoveryStatus,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub version: Option<String>,
    pub install_hint: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub detail: Option<String>,
    pub auth: ProviderAuth,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAuth {
    pub status: ForgeAuthStatus,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub account: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub host: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub detail: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<ProviderAccount>")]
    #[ts(optional)]
    pub accounts: Option<Vec<ProviderAccount>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAccount {
    pub host: String,
    pub account: String,
    pub active: bool,
    pub authenticated: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub error: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub environment_variable: Option<String>,
}
