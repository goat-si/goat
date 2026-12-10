//! Thread pull request and issue contract types.

use super::*;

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
