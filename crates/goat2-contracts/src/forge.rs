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

/// Continuation of a cross-repository search (`ProviderAcrossListCursor` plus a scope hash).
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
    /// Whether an explicit pull request watch is active for the thread that was asked about. Only
    /// `thread_pull_request` fills it. Absent when unknown; null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[schemars(with = "bool")]
    #[ts(optional)]
    pub watching: Option<bool>,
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

impl PullRequestRef {
    /// The check of every client frame that names a pull request.
    pub fn is_valid(&self) -> bool {
        let valid_host = !self.host.is_empty()
            && self.host.trim() == self.host
            && self.host.len() <= 512
            && !self.host.chars().any(char::is_control)
            && !self.host.contains(['/', '@', '?', '#', '\\']);
        let valid_repo = self.repository.len() <= 2048
            && !self.repository.chars().any(char::is_control)
            && self.repository.split('/').count() >= 2
            && self
                .repository
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != ".." && part == part.trim());
        valid_host && valid_repo
    }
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

mod git;
mod issues;

pub use git::*;
pub(crate) use issues::card_pull_requests_serde;
pub use issues::*;

#[cfg(test)]
mod tests {
    use super::PullRequestSummary;
    use serde_json::json;

    fn summary_json() -> serde_json::Value {
        json!({
            "host": "github.com", "repository": "acme/goat", "number": 7,
            "url": "https://github.com/acme/goat/pull/7", "state": "open", "title": "PR 7",
            "headBranch": "feat/7", "baseBranch": "main", "isDraft": false,
            "updatedAt": null, "syncedAt": "2026-12-22T00:00:00Z",
        })
    }

    #[test]
    fn forge_summary_carries_watching_both_ways() {
        for watching in [true, false] {
            let mut wire = summary_json();
            wire["watching"] = json!(watching);
            let parsed: PullRequestSummary = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), wire);
        }
    }

    #[test]
    fn forge_summary_without_watching_stays_readable_and_null_is_refused() {
        let parsed: PullRequestSummary = serde_json::from_value(summary_json()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), summary_json());
        let mut null = summary_json();
        null["watching"] = json!(null);
        assert!(serde_json::from_value::<PullRequestSummary>(null).is_err());
    }
}
