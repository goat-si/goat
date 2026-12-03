//! The UI's thread search (P5-S `search_threads`): titles and finished messages from the host's
//! search index. v1 `orchestration.searchThreads` (packages/contracts/src/threadSearch.ts:15-53,
//! orchestrationV2.ts:3746-3768 @ 916b5ccc1b2) with the hit fields the MCP `thread.search` match
//! has (orchestratorMcp.ts:646-662): title hits beside message hits, the card's title, status and
//! update time, paging, and the index's backfill progress while it is still being filled.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

use crate::limits::CARD_TITLE_MAX_CHARS;
use crate::{
    ProjectId, RunId, SearchSnippet, ThreadId, ThreadKind, ThreadKindKnown, ThreadSearchSource,
    ThreadStatus,
};

/// v1 `THREAD_SEARCH_QUERY_MAX_LENGTH` (threadSearch.ts:16); the query is trimmed first.
pub const THREAD_SEARCH_QUERY_MAX_CHARS: usize = 200;
/// v1 `OrchestrationSearchThreadsInput.limit` (threadSearch.ts:24): 1..=50.
pub const THREAD_SEARCH_LIMIT_MAX: u32 = 50;
/// At most this many `projectIds` in one search.
pub const THREAD_SEARCH_PROJECT_IDS_MAX: usize = 200;
/// At most this many `kinds` in one search.
pub const THREAD_SEARCH_KINDS_MAX: usize = 10;
/// At most this many peer `hosts` in one targeted retry search.
pub const THREAD_SEARCH_HOSTS_MAX: usize = 32;
/// Maximum character length for a peer host id in `search_threads.hosts` / `unavailableHosts`.
pub const THREAD_SEARCH_HOST_ID_MAX_CHARS: usize = 128;

/// `search_threads.limit`: 1..=[THREAD_SEARCH_LIMIT_MAX] (null and other values refused).
pub(crate) fn search_limit<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let n = u32::deserialize(d)?;
    if (1..=THREAD_SEARCH_LIMIT_MAX).contains(&n) {
        Ok(Some(n))
    } else {
        Err(de::Error::custom("invalid input"))
    }
}

/// `search_threads.projectIds`: at most [THREAD_SEARCH_PROJECT_IDS_MAX] (null refused).
pub(crate) fn search_project_ids<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<ProjectId>>, D::Error> {
    let ids = Vec::<ProjectId>::deserialize(d)?;
    if ids.len() <= THREAD_SEARCH_PROJECT_IDS_MAX {
        Ok(Some(ids))
    } else {
        Err(de::Error::custom("invalid input"))
    }
}

/// `search_threads.kinds`: at most [THREAD_SEARCH_KINDS_MAX] known kinds (null/unknown refused).
pub(crate) fn search_kinds<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<ThreadKind>>, D::Error> {
    let kinds = Vec::<ThreadKindKnown>::deserialize(d)?;
    if kinds.len() <= THREAD_SEARCH_KINDS_MAX {
        Ok(Some(kinds.into_iter().map(ThreadKind::from).collect()))
    } else {
        Err(de::Error::custom("invalid input"))
    }
}

/// Schema helper matching [search_hosts] / [unavailable_host_id]: 1..=128 chars with at least one
/// non-whitespace character.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub(crate) struct SearchHostIdSchema(
    #[schemars(length(min = 1, max = 128), regex(pattern = r"\S"))] String,
);

/// `search_threads.hosts`: 1..=[THREAD_SEARCH_HOSTS_MAX] non-empty bounded host ids (null refused).
pub(crate) fn search_hosts<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<String>>, D::Error> {
    let hosts = Vec::<String>::deserialize(d)?;
    if hosts.is_empty()
        || hosts.len() > THREAD_SEARCH_HOSTS_MAX
        || hosts
            .iter()
            .any(|h| h.trim().is_empty() || h.chars().count() > THREAD_SEARCH_HOST_ID_MAX_CHARS)
    {
        Err(de::Error::custom("invalid input"))
    } else {
        Ok(Some(hosts))
    }
}

fn unavailable_host_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let id = String::deserialize(d)?;
    if id.trim().is_empty() || id.chars().count() > THREAD_SEARCH_HOST_ID_MAX_CHARS {
        Err(de::Error::custom("invalid input"))
    } else {
        Ok(id)
    }
}

fn unavailable_host_list<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<UnavailableSearchHost>>, D::Error> {
    let hosts = Vec::<UnavailableSearchHost>::deserialize(d)?;
    if hosts.len() <= THREAD_SEARCH_HOSTS_MAX {
        Ok(Some(hosts))
    } else {
        Err(de::Error::custom("invalid input"))
    }
}

fn hit_title<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let title = String::deserialize(d)?;
    if title.chars().count() <= CARD_TITLE_MAX_CHARS {
        Ok(title)
    } else {
        Err(de::Error::custom("invalid input"))
    }
}

fn hit_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ThreadSearchHit>, D::Error> {
    let hits = Vec::<ThreadSearchHit>::deserialize(d)?;
    if hits.len() <= THREAD_SEARCH_LIMIT_MAX as usize {
        Ok(hits)
    } else {
        Err(de::Error::custom("invalid input"))
    }
}

/// One matching thread: its best hit (newest matching message, else its title).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSearchHit {
    pub thread_id: ThreadId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub project_id: Option<ProjectId>,
    /// The card's title (at most [CARD_TITLE_MAX_CHARS] characters).
    #[serde(deserialize_with = "hit_title")]
    #[schemars(length(max = 200))]
    pub title: String,
    pub status: ThreadStatus,
    /// The card's last update (RFC 3339).
    pub updated_at: String,
    pub archived: bool,
    /// `title`, `user` (a person's message) or `assistant` (a finished answer).
    pub source: ThreadSearchSource,
    /// At most 240 UTF-16 units around the match (v1 `buildSearchSnippet`).
    pub snippet: SearchSnippet,
    /// The message the snippet is from; absent for a title hit.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub message_id: Option<String>,
    /// When that message was written; absent for a title hit.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub message_created_at: Option<String>,
    /// The run of an answer hit. Message ids can repeat across runs in older logs (ACP before
    /// P2-B's fix), so a jump to the hit addresses the turn by (runId, messageId).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub run_id: Option<RunId>,
    /// Thread kind (`user`, `bot`, `worker`); absent from older peers.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ThreadKind")]
    pub kind: Option<ThreadKind>,
    /// Present and `true` when the thread is a side chat; absent otherwise or from older peers.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub side_chat: Option<bool>,
    /// Display name of the remote machine for federated peer hits; absent for local hits or when unnamed.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host_name: Option<String>,
    /// Remote machine/host identity when the hit came from a federated peer; absent for local hits.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub host: Option<String>,
}

/// How far the index's background fill has come (threads read of all threads).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSearchProgress {
    pub indexed: u32,
    pub total: u32,
}

/// Why a remote machine could not answer a federated thread search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableSearchHostReason {
    Offline,
    TimedOut,
}

/// One remote machine that could not answer a federated thread search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UnavailableSearchHost {
    /// Stable remote machine identifier (`deviceId`, falling back to `peerId`).
    #[serde(deserialize_with = "unavailable_host_id")]
    #[schemars(with = "SearchHostIdSchema")]
    pub host: String,
    /// Human-readable machine display name (at most [CARD_TITLE_MAX_CHARS] characters).
    #[serde(deserialize_with = "hit_title")]
    #[schemars(length(max = 200))]
    pub name: String,
    /// Why this machine did not answer (`offline` or `timed_out`).
    pub reason: UnavailableSearchHostReason,
}

/// `command_result.value.searchThreads`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSearchResults {
    /// Newest first (the thread's last update), one per thread, this page only.
    #[serde(deserialize_with = "hit_list")]
    #[schemars(length(max = 50))]
    pub matches: Vec<ThreadSearchHit>,
    /// Matching threads across all pages.
    pub total: u32,
    /// Another page follows (`nextOffset`).
    pub has_more: bool,
    /// The `offset` of the next page, `null` on the last page.
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<u32>")]
    pub next_offset: Option<u32>,
    /// The scan stopped at its row cap, so older matches may be missing (v1 `truncated`).
    pub truncated: bool,
    /// False while the index is still being filled after a start or rebuild: results can miss
    /// threads not read yet; `indexProgress` says how far it is.
    pub index_complete: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub index_progress: Option<ThreadSearchProgress>,
    /// Remote machines that could not answer this federated search; absent when all hosts answered.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unavailable_host_list"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<UnavailableSearchHost>", length(max = 32))]
    pub unavailable_hosts: Option<Vec<UnavailableSearchHost>>,
}
