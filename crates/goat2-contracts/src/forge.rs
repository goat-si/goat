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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestListState {
    All,
    Open,
    Closed,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestInvolvement {
    All,
    Reviewing,
    Authored,
    Assigned,
    Mentions,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestListCursor {
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub updated_before: String,
    pub delivered: u32,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<NonZeroU32>", length(max = 128))]
    pub seen_at: Option<Vec<u32>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String", length(min = 1, max = 4096))]
    pub resume_after: Option<String>,
    #[schemars(regex(pattern = r"^[0-9a-f]{64}$"))]
    pub scope_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestListResult {
    pub scope_id: String,
    pub host: String,
    pub repository: String,
    pub items: Vec<PullRequestSummary>,
    pub truncated: bool,
    pub continues: bool,
    /// Advanced filters applied by the provider, so clients do not re-filter truncated summaries.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "server_filtered_fields"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>", length(min = 1, max = 3), extend("items" = {"enum":["review", "checks", "labels"]}, "uniqueItems" = true))]
    pub server_filtered_fields: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PullRequestListCursor")]
    pub next_cursor: Option<PullRequestListCursor>,
}

fn server_filtered_fields<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<String>>, D::Error> {
    let fields: Option<Vec<String>> = crate::serde_util::present_nonnull(d)?;
    if fields.as_ref().is_some_and(|fields| {
        let mut seen = std::collections::HashSet::new();
        fields.is_empty()
            || fields.len() > 3
            || fields.iter().any(|field| {
                !["review", "checks", "labels"].contains(&field.as_str()) || !seen.insert(field)
            })
    }) {
        return Err(serde::de::Error::custom("invalid server filtered fields"));
    }
    Ok(fields)
}

/// Whose pull requests a cross-repository search returns (GitHub search qualifiers on the viewer login).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PullRequestSearchRelation {
    /// No viewer qualifier; only allowed with a repository or organization filter.
    All,
    /// `involves:<viewer>`.
    Involved,
    /// `author:<viewer>`.
    Authored,
    /// `review-requested:<viewer>`.
    ReviewRequested,
    /// `assignee:<viewer>`.
    Assigned,
}

/// One row a search page already delivered at its `updatedBefore` boundary.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestSearchSeen {
    #[schemars(length(min = 3, max = 201))]
    pub repository: String,
    pub number: NonZeroU32,
}

/// Continuation of a cross-repository search (T3 Code `ProviderAcrossListCursor` plus a scope hash).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestSearchCursor {
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub updated_before: String,
    #[schemars(length(max = 128))]
    pub seen_at: Vec<PullRequestSearchSeen>,
    #[schemars(regex(pattern = r"^[0-9a-f]{64}$"))]
    pub scope_hash: String,
}

/// One page of a cross-repository pull request search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestSearchResult {
    pub scope_id: String,
    pub host: String,
    /// The search text sent to the forge, for display and for agents.
    pub query: String,
    pub items: Vec<PullRequestSummary>,
    pub truncated: bool,
    /// Requested repositories the forge's search index says nothing about.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub unresolved: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PullRequestSearchCursor")]
    pub next_cursor: Option<PullRequestSearchCursor>,
}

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

/// A bounded pull request list label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestSummaryLabel {
    #[schemars(length(min = 1, max = 512))]
    pub name: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    #[schemars(regex(pattern = "^[0-9a-fA-F]{6}$"))]
    pub color: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "Vec<PullRequestSummaryLabel>", length(max = 20))]
    pub labels: Option<Box<Vec<PullRequestSummaryLabel>>>,
    /// True when the authenticated viewer is requested as a reviewer (v1 `PullRequestListEntry.viewerReviewRequested`,
    /// `packages/contracts/src/pullRequest.ts:379` @ `064e2b2814d`). Absent when unknown; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub viewer_review_requested: Option<bool>,
    /// RFC 3339 timestamp when the pull request was merged (v1 `ThreadPullRequestSnapshot.mergedAt`,
    /// `packages/contracts/src/threadPullRequest.ts:47` @ `064e2b2814d`). Absent when not merged or unknown; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub merged_at: Option<String>,
    /// RFC 3339 timestamp when the pull request was closed (v1 `ThreadPullRequestSnapshot.closedAt`,
    /// `packages/contracts/src/threadPullRequest.ts:46` @ `064e2b2814d`). Absent when not closed or unknown; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub closed_at: Option<String>,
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("additionalProperties" = false))]
pub struct PullRequestRef {
    pub host: String,
    pub repository: String,
    pub number: NonZeroU32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestMergeQueueRemoval {
    pub id: String,
    pub removed_at: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestMergeQueue {
    pub enabled: bool,
    pub auto_merge_allowed: bool,
    pub entry_state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestClosingIssue {
    pub number: u32,
    pub title: String,
    pub state: String,
    pub url: String,
    pub repository: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestClosingIssues {
    pub total_count: u32,
    pub issues: Vec<PullRequestClosingIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestDetail {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestMergeQueue")]
    #[ts(optional)]
    pub merge_queue: Option<Box<PullRequestMergeQueue>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub maintainer_can_modify: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub can_edit_maintainer_edits: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestClosingIssues")]
    #[ts(optional)]
    pub closing_issues: Option<Box<PullRequestClosingIssues>>,
    pub summary: PullRequestSummary,
    /// Provider merge state; unknown future values are preserved.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "String")]
    #[ts(optional)]
    pub merge_state_status: Option<String>,
    /// Number of commits the branch is behind its base, when known.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "u32")]
    #[ts(optional)]
    pub behind_by: Option<u32>,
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestMergeQueueRemoval")]
    #[ts(optional)]
    pub merge_queue_removal: Option<PullRequestMergeQueueRemoval>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestActor>")]
    #[ts(optional)]
    pub assignees: Option<Vec<PullRequestActor>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestMilestoneDetail")]
    #[ts(optional)]
    pub milestone: Option<PullRequestMilestoneDetail>,
    /// Base-branch required check names, absent when policy is unavailable.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<String>", length(max = 100))]
    #[ts(optional)]
    pub required_contexts: Option<Box<Vec<String>>>,
    /// Required-check policy, absent for providers that do not expose it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "RequiredCheckPolicy")]
    #[ts(optional)]
    pub required_policy: Option<Box<RequiredCheckPolicy>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RequiredCheckPolicyState {
    Complete,
    Incomplete,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequiredCheckContext {
    pub name: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u32>")]
    pub app_id: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequiredCheckApp {
    pub name: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub url: Option<String>,
    pub app_id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequiredCheckPolicy {
    pub state: RequiredCheckPolicyState,
    #[schemars(length(max = 100))]
    pub contexts: Vec<RequiredCheckContext>,
    #[schemars(length(max = 100))]
    pub check_apps: Vec<RequiredCheckApp>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestMilestone {
    pub number: std::num::NonZeroU32,
    pub title: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub description: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub due_on: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestMilestoneDetail {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<PullRequestMilestone>")]
    pub current: Option<PullRequestMilestone>,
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
/// Scope availability for the authenticated GitHub credential. No secret or header values are exposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForgeTokenDiagnostics {
    pub kind: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub missing_scopes: Option<Vec<String>>,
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderAuth")]
    pub publish_auth: Option<ProviderAuth>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ForgeTokenDiagnostics")]
    pub token_diagnostics: Option<ForgeTokenDiagnostics>,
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

/// Answer to `thread_pull_request`: the linked pull request(s) for a thread, if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPullRequestStatus {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<PullRequestSummary>")]
    pub pull_request: Option<PullRequestSummary>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "PullRequestDetail")]
    #[ts(optional)]
    pub detail: Option<PullRequestDetail>,
    /// All pull requests linked to the thread when non-empty.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "Vec<PullRequestSummary>")]
    #[ts(optional)]
    pub pull_requests: Option<Vec<PullRequestSummary>>,
}

/// Wire-only compact pull request and watch summary projected onto [crate::ThreadCard::pull_requests].
/// Never written to card.json, checkpoints, goat.jsonl or cards.sqlite (the store strips it).
/// Derived from GOAT v1 `ThreadPullRequestLink` + `ThreadPullRequestSnapshot` +
/// `ThreadPullRequestWatch` (`packages/contracts/src/threadPullRequest.ts:38-153` @ `064e2b2814d`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCardPullRequest {
    pub host: String,
    pub repository: String,
    pub number: NonZeroU32,
    pub url: String,
    pub state: PullRequestState,
    /// At most [crate::limits::CARD_TITLE_MAX_CHARS] characters.
    pub title: String,
    pub head_branch: String,
    pub base_branch: String,
    pub is_draft: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub updated_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub merged_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub closed_at: Option<String>,
    /// When the PR was linked to this thread (RFC 3339). Used by auto-settle rules to ignore
    /// links attached after merge/close (v1 `ThreadSettlementService.ts:92-100`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub linked_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PullRequestReviewDecision")]
    pub review_decision: Option<PullRequestReviewDecision>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PullRequestChecksState")]
    pub checks_state: Option<PullRequestChecksState>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PullRequestMergeability")]
    pub mergeability: Option<PullRequestMergeability>,
    /// True when an explicit PR watch is active for this thread + PR (blocks auto-settlement,
    /// v1 `ThreadSettlementService.ts:163`). Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub watching: bool,
    /// True when an active explicit PR watch holds the thread in Working/Waiting while checks
    /// have not finished (v1 `checksPending !== false`, `orchestrationV2PendingBackgroundWork.ts:347`).
    /// Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub watch_holding: bool,
    /// When the active PR watch started (RFC 3339). Absent when not watching; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub watch_started_at: Option<String>,
}

/// Serde adapter for `ThreadCard.pull_requests`: absent when empty, rejects explicit `null`, and
/// enforces `CARD_PULL_REQUESTS_MAX` (32) on both serialize and deserialize.
pub(crate) mod card_pull_requests_serde {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    use crate::{ThreadCardPullRequest, limits::CARD_PULL_REQUESTS_MAX};

    pub fn serialize<S: Serializer>(
        value: &Option<Vec<ThreadCardPullRequest>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(list) if list.len() > CARD_PULL_REQUESTS_MAX => {
                Err(<S::Error as ser::Error>::custom(format!(
                    "pullRequests exceeds max length {CARD_PULL_REQUESTS_MAX}"
                )))
            }
            Some(list) => serializer.serialize_some(list),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<ThreadCardPullRequest>>, D::Error> {
        let list = Vec::<ThreadCardPullRequest>::deserialize(deserializer)?;
        if list.len() > CARD_PULL_REQUESTS_MAX {
            return Err(<D::Error as de::Error>::custom(format!(
                "pullRequests exceeds max length {CARD_PULL_REQUESTS_MAX}"
            )));
        }
        Ok(Some(list))
    }
}

/// Repository-scoped issue identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueRef {
    pub host: String,
    pub repository: String,
    pub number: NonZeroU32,
}
impl From<IssueRef> for PullRequestRef {
    fn from(issue: IssueRef) -> Self {
        Self {
            host: issue.host,
            repository: issue.repository,
            number: issue.number,
        }
    }
}

/// Bounded issue detail returned by the forge issue read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueDetail {
    #[schemars(length(min = 1, max = 255))]
    pub host: String,
    #[schemars(length(min = 3, max = 512))]
    pub repository: String,
    pub number: NonZeroU32,
    #[schemars(length(min = 1, max = 2048))]
    pub url: String,
    #[schemars(length(min = 1, max = 1024))]
    pub title: String,
    pub state: IssueState,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub state_reason: Option<String>,
    #[schemars(length(max = 4096))]
    pub body: String,
    pub comment_count: u32,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<IssueActor>")]
    pub author: Option<IssueActor>,
    #[schemars(length(max = 100))]
    pub labels: Vec<IssueLabel>,
    #[schemars(length(max = 100))]
    pub assignees: Vec<IssueActor>,
    /// The body is a bounded prefix; open the issue on its forge for the full text.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub body_truncated: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum IssueState {
    Open,
    Closed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueActor {
    #[schemars(length(min = 1, max = 100))]
    pub login: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub name: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub avatar_url: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IssueLabel {
    #[schemars(length(min = 1, max = 256))]
    pub name: String,
    #[schemars(regex(pattern = "^[0-9a-fA-F]{6}$"))]
    pub color: String,
}

/// One bounded, repository-scoped issue comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueComment {
    pub id: u64,
    #[schemars(length(max = 2048))]
    pub url: String,
    #[schemars(length(max = 4096))]
    pub body: String,
    #[schemars(length(max = 64))]
    pub created_at: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<IssueActor>")]
    pub author: Option<IssueActor>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub truncated: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueCommentPage {
    #[schemars(length(max = 20))]
    pub items: Vec<IssueComment>,
    pub has_older: bool,
    /// Actual server page; required for a request for the current last page (`page: 0`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u16", range(min = 1, max = 15000))]
    pub page: Option<u16>,
}

/// Repository-scoped issue search; filters are interpreted by the host, never as raw qualifiers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("allOf" = [
    {"if": {"required": ["createdSince"]}, "then": {"required": ["expectedAccountId", "expectedHost", "expectedRepository"], "properties": {"state": {"const": "open"}, "query": {"const": ""}, "labels": {"maxItems": 0}, "assignedToMe": {"const": false}, "page": {"const": 1}}, "not": {"required": ["offset"]}}},
    {"if": {"anyOf": [{"required": ["expectedAccountId"]}, {"required": ["expectedHost"]}, {"required": ["expectedRepository"]}]}, "then": {"required": ["createdSince"]}}
]))]
pub struct IssueSearchInput {
    pub state: IssueState,
    #[schemars(length(max = 256))]
    pub query: String,
    #[schemars(length(max = 10))]
    pub labels: Vec<String>,
    pub assigned_to_me: bool,
    #[schemars(range(min = 1, max = 34))]
    pub page: u16,
    /// Offset inside a search page when its response exceeded the frame budget.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u8", range(max = 29))]
    pub offset: Option<u8>,
    /// A first-page-only, viewer-authored creation search for reconciling an uncertain create.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        regex(pattern = r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$")
    )]
    pub created_since: Option<String>,
    /// Viewer identity from the original create attempt, checked under the search credential.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 512),
        regex(
            pattern = r"^[^\s\x00-\x1f\x7f-\x9f](?:[^\x00-\x1f\x7f-\x9f]*[^\s\x00-\x1f\x7f-\x9f])?$"
        )
    )]
    pub expected_account_id: Option<String>,
    /// Expected checkout origin for a reconciliation search.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 255),
        regex(
            pattern = r"^[^\s\x00-\x1f\x7f-\x9f](?:[^\x00-\x1f\x7f-\x9f]*[^\s\x00-\x1f\x7f-\x9f])?$"
        )
    )]
    pub expected_host: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 512),
        regex(
            pattern = r"^[^\s\x00-\x1f\x7f-\x9f](?:[^\x00-\x1f\x7f-\x9f]*[^\s\x00-\x1f\x7f-\x9f])?$"
        )
    )]
    pub expected_repository: Option<String>,
}

impl IssueSearchInput {
    /// This special mode never accepts raw search qualifiers or pagination.
    pub fn valid_created_since(&self) -> bool {
        if self.created_since.is_none() {
            return self.expected_account_id.is_none()
                && self.expected_host.is_none()
                && self.expected_repository.is_none();
        }
        self.created_since.as_ref().is_some_and(|value| {
            let bytes = value.as_bytes();
            bytes.len() == 20
                && bytes.iter().enumerate().all(|(i, b)| match i {
                    4 | 7 => *b == b'-',
                    10 => *b == b'T',
                    13 | 16 => *b == b':',
                    19 => *b == b'Z',
                    _ => b.is_ascii_digit(),
                })
                && crate::serde_util::is_rfc3339(value)
                && self.state == IssueState::Open
                && self.page == 1
                && self.offset.is_none()
                && self.query.is_empty()
                && self.labels.is_empty()
                && !self.assigned_to_me
                && self.expected_account_id.as_ref().is_some_and(|id| {
                    !id.is_empty()
                        && id.len() <= 512
                        && id.trim() == id
                        && !id.chars().any(char::is_control)
                })
                && self.expected_host.as_ref().is_some_and(|host| {
                    !host.is_empty()
                        && host.len() <= 255
                        && host.trim() == host
                        && !host.chars().any(char::is_control)
                })
                && self.expected_repository.as_ref().is_some_and(|repo| {
                    !repo.is_empty()
                        && repo.len() <= 512
                        && repo.trim() == repo
                        && !repo.chars().any(char::is_control)
                })
        })
    }
}

/// Search row intentionally omits the issue body; opening it performs a detail read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueListItem {
    #[schemars(length(min = 1, max = 255))]
    pub host: String,
    #[schemars(length(min = 3, max = 512))]
    pub repository: String,
    pub number: NonZeroU32,
    #[schemars(length(min = 1, max = 2048))]
    pub url: String,
    #[schemars(length(min = 1, max = 1024))]
    pub title: String,
    pub state: IssueState,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub state_reason: Option<String>,
    pub comment_count: u32,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<IssueActor>")]
    pub author: Option<IssueActor>,
    #[schemars(length(max = 100))]
    pub labels: Vec<IssueLabel>,
    #[schemars(length(max = 100))]
    pub assignees: Vec<IssueActor>,
    #[schemars(length(max = 64))]
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueSearchPage {
    #[schemars(length(max = 30))]
    pub items: Vec<IssueListItem>,
    pub has_more: bool,
    pub incomplete: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u16", range(min = 1, max = 34))]
    pub next_page: Option<u16>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u8", range(max = 29))]
    pub next_offset: Option<u8>,
}
