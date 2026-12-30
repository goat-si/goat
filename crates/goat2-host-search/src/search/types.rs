//! Core search request, result, match, and error types.

use goat2_contracts::{ProjectId, ThreadId, ThreadKind, ThreadSearchSource, ThreadStatus};

use super::schema::SCHEMA_VERSION;
use super::scope;

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("search index: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("search index: migration preflight: {0}")]
    MigrationPreflight(#[from] goat2_thread_store::sqlite_space::MigrationPreflightError),
    #[error("search index: storage compaction already in progress")]
    CompactionInProgress,
    #[error("search index: WAL size: {0}")]
    WalSize(#[from] std::io::Error),
    #[error("search index: thread store: {0}")]
    Store(String),
    #[error("search index: schema {0} is not {SCHEMA_VERSION}")]
    Schema(String),
}

pub type SearchResult<T> = Result<T, SearchError>;

pub(super) fn store_err(e: impl std::fmt::Display) -> SearchError {
    SearchError::Store(e.to_string())
}

/// A search (v1 `ThreadMatchQuery` / `goat_thread_search` filters on one machine).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchRequest {
    pub query: String,
    /// A person reads the answer. Otherwise another machine leaves out chats that hold Google
    /// Workspace data.
    pub for_person: bool,
    /// Only threads in these projects (v1 `projectIds`); None searches every project.
    pub project_ids: Option<Vec<ProjectId>>,
    pub include_archived: bool,
    /// Titles only, no message search (v1 `titlesOnly`).
    pub titles_only: bool,
    /// Only threads with one of these kinds; None searches every kind (applied in SQL before limit).
    pub kinds: Option<Vec<ThreadKind>>,
    /// When true, exclude side-chat threads in SQL before limit.
    pub exclude_side_chats: bool,
    /// Only threads with one of these card statuses.
    pub statuses: Option<Vec<ThreadStatus>>,
    /// RFC 3339 bounds on the thread's last update: `>= after`, `< before`.
    pub updated_after: Option<String>,
    pub updated_before: Option<String>,
    /// Threads the caller already lists, left out before the limits.
    pub exclude: Vec<ThreadId>,
    /// Optional targeted peer host ids to retry (skips local + other peers when `Some`).
    pub hosts: Option<Vec<String>>,
    /// Page size (v1 default 50, at most 50 over MCP).
    pub limit: usize,
    pub offset: usize,
    /// Only these threads (a `thread` or `subtree` search, see [scope]); None searches every
    /// thread, an empty list none.
    pub thread_ids: Option<Vec<ThreadId>>,
    /// RFC 3339 bounds on the message's own time: `>= message_after`, `< message_before`.
    pub message_after: Option<String>,
    pub message_before: Option<String>,
    /// Only messages by these roles.
    pub roles: Option<Vec<MessageRole>>,
    /// Hits kept per thread: 0 or 1 is v1's one best hit per thread, threads newest first; more keeps
    /// up to that many best hits of each thread, newest message first.
    pub hits_per_thread: usize,
    /// Messages returned on each side of a message hit, at most [CONTEXT_MAX] (0: none).
    pub context: usize,
    /// A `thread` / `subtree` search of another machine: the root it starts at, resolved there
    /// against that machine's cards ([scope::resolve_scope_root]). Never set for a local search.
    pub scope_root: Option<scope::ScopeRoot>,
}

/// At most this many neighbouring messages on each side of a hit.
pub const CONTEXT_MAX: usize = 3;
/// At most this many hits of one thread.
pub const HITS_PER_THREAD_MAX: usize = 20;
/// A neighbouring message's text is cut to this many characters.
pub const CONTEXT_TEXT_CHARS: usize = 160;

impl SearchRequest {
    /// A message filter (time or role) is set: titles are not matched, only messages.
    pub fn filters_messages(&self) -> bool {
        self.message_after.is_some() || self.message_before.is_some() || self.roles.is_some()
    }

    /// The request uses what `/mesh/search` (`search_threads/1`) cannot carry: thread ids of this
    /// machine, message filters, several hits per thread or context. Such a search never fans out,
    /// since an older peer would ignore the fields and answer a wider search.
    pub fn local_only(&self) -> bool {
        self.thread_ids.is_some()
            || self.scope_root.is_some()
            || self.filters_messages()
            || self.hits_per_thread > 1
            || self.context > 0
    }

    /// Only a peer that advertises `search_threads.scoped/1` may answer this request: it has a scope
    /// root, a message filter, several hits per thread or context, which an older peer would drop
    /// and answer a wider search.
    pub fn needs_scoped_peer(&self) -> bool {
        self.local_only()
    }
}

/// Who wrote an indexed message (tool output is never indexed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageRole {
    User,
    Assistant,
}

impl MessageRole {
    /// The `messages.role` value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

/// A message next to a hit in its thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMessage {
    pub message_id: String,
    pub role: MessageRole,
    pub created_at: String,
    /// The start of the message, at most [CONTEXT_TEXT_CHARS] characters on one line.
    pub text: String,
}

/// The messages before and after a hit, oldest first on each side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MatchContext {
    pub before: Vec<ContextMessage>,
    pub after: Vec<ContextMessage>,
}

/// One matching thread.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchMatch {
    pub thread_id: ThreadId,
    pub project_id: Option<ProjectId>,
    pub title: String,
    pub status: ThreadStatus,
    pub updated_at: String,
    pub archived: bool,
    /// A finished message that matched, else the title.
    pub source: ThreadSearchSource,
    pub snippet: String,
    /// The matched message (an input id for a person's message, else the assistant message id).
    pub message_id: Option<String>,
    pub message_created_at: Option<String>,
    /// An answer's run (message ids can repeat across runs in older ACP logs); None for a
    /// person's message or a title.
    pub run_id: Option<String>,
    /// Remote machine/host identity for federated peer hits; `None` for local hits.
    pub host: Option<String>,
    pub host_name: Option<String>,
    pub kind: Option<ThreadKind>,
    pub side_chat: Option<bool>,
    /// The hit's neighbouring messages, when the request asked for context.
    pub context: Option<MatchContext>,
}

/// How far the backfill of an incomplete index got, for "Indexing 120 of 980 threads".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub indexed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchResults {
    pub matches: Vec<SearchMatch>,
    /// Matching threads considered (at most 1,000, v1 `MATCH_SCAN_LIMIT`).
    pub total: usize,
    /// More matched than the limits let through; narrow the filters.
    pub truncated: bool,
    /// Offset of the next page.
    pub next_offset: Option<usize>,
    /// False while the backfill still lacks threads: the matches may miss them.
    pub index_complete: bool,
    /// Set while the index is incomplete.
    pub progress: Option<Progress>,
    /// Non-fatal warnings from remote peers (timeout, unsupported capability, or error).
    pub peer_warnings: Vec<String>,
    /// Structured remote machines that did not answer (`offline` or `timed_out`).
    pub unavailable_hosts: Vec<goat2_contracts::UnavailableSearchHost>,
    /// Peers were connected but not asked, because the request is [SearchRequest::local_only]:
    /// the matches are this machine's only.
    pub local_only: bool,
}

/// What a start-up catch-up did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub threads: usize,
    /// Threads read from their folders.
    pub read: usize,
    /// Index rows of threads that no longer exist, removed.
    pub removed: usize,
    /// Threads an incomplete index lacks, left for the backfill.
    pub not_indexed: usize,
    pub failed: usize,
    pub millis: u64,
}
