//! The UI's thread search (P5-S `search_threads`): titles and finished messages from the host's
//! search index. v1 `orchestration.searchThreads` (packages/contracts/src/threadSearch.ts:15-53,
//! orchestrationV2.ts:3746-3768 @ 916b5ccc1b2) with the hit fields the MCP `thread.search` match
//! has (orchestratorMcp.ts:646-662): title hits beside message hits, the card's title, status and
//! update time, paging, and the index's backfill progress while it is still being filled.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ProjectId, RunId, ThreadId, ThreadSearchSource, ThreadStatus};

/// v1 `THREAD_SEARCH_QUERY_MAX_LENGTH` (threadSearch.ts:16); the query is trimmed first.
pub const THREAD_SEARCH_QUERY_MAX_CHARS: usize = 200;
/// v1 `OrchestrationSearchThreadsInput.limit` (threadSearch.ts:24): 1..=50.
pub const THREAD_SEARCH_LIMIT_MAX: u32 = 50;
/// At most this many `projectIds` in one search.
pub const THREAD_SEARCH_PROJECT_IDS_MAX: usize = 200;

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
    pub title: String,
    pub status: ThreadStatus,
    /// The card's last update (RFC 3339).
    pub updated_at: String,
    pub archived: bool,
    /// `title`, `user` (a person's message) or `assistant` (a finished answer).
    pub source: ThreadSearchSource,
    /// At most 240 characters around the match (v1 `buildSearchSnippet`).
    pub snippet: String,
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
}

/// How far the index's background fill has come (threads read of all threads).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSearchProgress {
    pub indexed: u32,
    pub total: u32,
}

/// `command_result.value.searchThreads`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSearchResults {
    /// Newest first (the thread's last update), one per thread, this page only.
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
}
