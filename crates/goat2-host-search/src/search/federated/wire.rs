//! Wire types and bounds validation for `/mesh/search` federated peer requests and responses.

use goat2_contracts::{
    MachineRef, ProjectId, THREAD_SEARCH_KINDS_MAX, THREAD_SEARCH_PROJECT_IDS_MAX,
    THREAD_SEARCH_QUERY_MAX_CHARS, ThreadId, ThreadKind, ThreadSearchRole, ThreadSearchScope,
    ThreadSearchSource, ThreadStatus,
};
use serde::{Deserialize, Serialize};

use super::super::peer_scope::{self, PeerSearchContext};
use super::super::rules::MATCH_SCAN_LIMIT;
use super::super::{Progress, SearchMatch, SearchRequest, SearchResults};

/// Maximum `exclude` entries accepted on a peer search wire request.
pub const PEER_SEARCH_MAX_EXCLUDE: usize = 500;

fn is_false(v: &bool) -> bool {
    !*v
}

fn at_most_one(n: &usize) -> bool {
    *n <= 1
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Wire request sent over `/mesh/search` after `mesh_hello`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSearchRequest {
    pub query: String,
    /// [SearchRequest::for_person]. An older caller does not say, which counts as an agent.
    #[serde(default, skip_serializing_if = "is_false")]
    pub for_person: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_ids: Option<Vec<ProjectId>>,
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default)]
    pub titles_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<ThreadKind>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub exclude_side_chats: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statuses: Option<Vec<ThreadStatus>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_before: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<ThreadId>,
    pub limit: usize,
    /// `search_threads.scoped/1` (W4-1): `thread` or `subtree`, rooted at `threadId` on the peer.
    /// These fields are sent only to a peer that advertises the capability (an older peer would
    /// ignore them and answer a wider search), and a plain search sends none of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ThreadSearchScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// RFC 3339 bounds on the message's own time: `>= messageAfter`, `< messageBefore`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles: Option<Vec<ThreadSearchRole>>,
    #[serde(default, skip_serializing_if = "at_most_one")]
    pub hits_per_thread: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub context: usize,
}

impl PeerSearchRequest {
    /// Builds a bounded wire request from an internal [`SearchRequest`].
    pub fn from_search_request(req: &SearchRequest, fetch_limit: usize) -> Self {
        let (scope, thread_id) = peer_scope::wire_scope(req);
        Self {
            query: req
                .query
                .chars()
                .take(THREAD_SEARCH_QUERY_MAX_CHARS)
                .collect(),
            for_person: req.for_person,
            project_ids: req.project_ids.as_ref().map(|ids| {
                ids.iter()
                    .take(THREAD_SEARCH_PROJECT_IDS_MAX)
                    .cloned()
                    .collect()
            }),
            include_archived: req.include_archived,
            titles_only: req.titles_only,
            kinds: req
                .kinds
                .as_ref()
                .map(|ks| ks.iter().take(THREAD_SEARCH_KINDS_MAX).cloned().collect()),
            exclude_side_chats: req.exclude_side_chats,
            statuses: req.statuses.clone(),
            updated_after: req.updated_after.clone(),
            updated_before: req.updated_before.clone(),
            exclude: req
                .exclude
                .iter()
                .take(PEER_SEARCH_MAX_EXCLUDE)
                .cloned()
                .collect(),
            limit: fetch_limit.clamp(1, MATCH_SCAN_LIMIT),
            scope,
            thread_id,
            message_after: req.message_after.clone(),
            message_before: req.message_before.clone(),
            roles: req
                .roles
                .as_ref()
                .map(|roles| roles.iter().copied().map(peer_scope::wire_role).collect()),
            hits_per_thread: req.hits_per_thread,
            context: req.context,
        }
    }

    /// Validates incoming wire bounds and converts into a local-only [`SearchRequest`] with
    /// `offset = 0`. A scope root stays a root: the caller resolves it against this machine's cards
    /// ([crate::search::scope::resolve_scope_root]) before searching.
    pub fn into_local_request(self) -> Result<SearchRequest, &'static str> {
        let trimmed = self.query.trim();
        let chars = trimmed.chars().count();
        if !(2..=THREAD_SEARCH_QUERY_MAX_CHARS).contains(&chars) {
            return Err("query length out of bounds");
        }
        if let Some(ids) = &self.project_ids
            && ids.len() > THREAD_SEARCH_PROJECT_IDS_MAX
        {
            return Err("too many projectIds");
        }
        if let Some(kinds) = &self.kinds
            && kinds.len() > THREAD_SEARCH_KINDS_MAX
        {
            return Err("too many kinds");
        }
        if self.exclude.len() > PEER_SEARCH_MAX_EXCLUDE {
            return Err("too many exclude entries");
        }
        if self.limit == 0 {
            return Err("limit must be at least 1");
        }
        let scoped = peer_scope::check(&self)?;
        Ok(SearchRequest {
            query: trimmed.to_owned(),
            project_ids: self.project_ids,
            include_archived: self.include_archived,
            titles_only: self.titles_only,
            kinds: self.kinds,
            exclude_side_chats: self.exclude_side_chats,
            statuses: self.statuses,
            updated_after: self.updated_after,
            updated_before: self.updated_before,
            exclude: self.exclude,
            hosts: None,
            limit: self.limit.min(MATCH_SCAN_LIMIT),
            offset: 0,
            scope_root: scoped.scope_root,
            message_after: scoped.message_after,
            message_before: scoped.message_before,
            roles: scoped.roles,
            hits_per_thread: scoped.hits_per_thread,
            context: scoped.context,
            ..SearchRequest::default()
        })
    }
}

/// One serialized search hit returned by a peer over `/mesh/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSearchHit {
    pub thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    pub title: String,
    pub status: ThreadStatus,
    pub updated_at: String,
    pub archived: bool,
    pub source: ThreadSearchSource,
    pub snippet: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ThreadKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_chat: Option<bool>,
    /// The hit's neighbouring messages, when a scoped request asked for `context`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<PeerSearchContext>,
}

impl From<SearchMatch> for PeerSearchHit {
    fn from(m: SearchMatch) -> Self {
        Self {
            thread_id: m.thread_id,
            project_id: m.project_id,
            title: m.title,
            status: m.status,
            updated_at: m.updated_at,
            archived: m.archived,
            source: m.source,
            snippet: m.snippet,
            message_id: m.message_id,
            message_created_at: m.message_created_at,
            run_id: m.run_id,
            kind: m.kind,
            side_chat: m.side_chat,
            context: m.context.map(PeerSearchContext::from),
        }
    }
}

impl From<PeerSearchHit> for SearchMatch {
    fn from(h: PeerSearchHit) -> Self {
        Self {
            thread_id: h.thread_id,
            project_id: h.project_id,
            title: h.title,
            status: h.status,
            updated_at: h.updated_at,
            archived: h.archived,
            source: h.source,
            snippet: h.snippet,
            message_id: h.message_id,
            message_created_at: h.message_created_at,
            run_id: h.run_id,
            kind: h.kind,
            side_chat: h.side_chat,
            host: None,
            host_name: None,
            context: h.context.map(super::super::MatchContext::from),
        }
    }
}

/// Wire progress payload for peer search responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSearchProgress {
    pub indexed: usize,
    pub total: usize,
}

/// Local search results returned inside [`PeerSearchResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSearchResultsPayload {
    pub matches: Vec<PeerSearchHit>,
    pub total: usize,
    pub truncated: bool,
    pub index_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<PeerSearchProgress>,
}

impl From<SearchResults> for PeerSearchResultsPayload {
    fn from(res: SearchResults) -> Self {
        Self {
            matches: res.matches.into_iter().map(PeerSearchHit::from).collect(),
            total: res.total,
            truncated: res.truncated,
            index_complete: res.index_complete,
            progress: res.progress.map(|p| PeerSearchProgress {
                indexed: p.indexed,
                total: p.total,
            }),
        }
    }
}

impl From<PeerSearchResultsPayload> for SearchResults {
    fn from(payload: PeerSearchResultsPayload) -> Self {
        Self {
            matches: payload.matches.into_iter().map(SearchMatch::from).collect(),
            total: payload.total,
            truncated: payload.truncated,
            next_offset: None,
            index_complete: payload.index_complete,
            progress: payload.progress.map(|p| Progress {
                indexed: p.indexed,
                total: p.total,
            }),
            peer_warnings: Vec::new(),
            unavailable_hosts: Vec::new(),
            local_only: false,
        }
    }
}

/// Wire response returned by a peer on `/mesh/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSearchResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<PeerSearchResultsPayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl PeerSearchResponse {
    pub fn ok(machine: MachineRef, results: SearchResults) -> Self {
        Self {
            ok: true,
            machine: Some(machine),
            results: Some(PeerSearchResultsPayload::from(results)),
            error: None,
        }
    }

    pub fn err(machine: Option<MachineRef>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            machine,
            results: None,
            error: Some(message.into()),
        }
    }
}
