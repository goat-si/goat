//! Multi-machine federated thread search fan-out over Pen 2.
//!
//! Queries the local [`SearchIndex`] and all connected, identity-verified peer hosts concurrently
//! with bounded concurrency and a strict per-peer timeout. A slow, disconnected, unsupported, or
//! failing peer never fails the overall search: it is logged as a warning and recorded in
//! `peer_warnings`, preserving all results from the local index and healthy peers.
//!
//! Anti-loop invariant: peer hosts serving [`crate::ws::peer::PEER_SEARCH_PATH`] always execute
//! [`crate::search::run_search`] against their local index only and never re-fan-out to other
//! peers.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::SinkExt;
use futures_util::stream::{FuturesUnordered, StreamExt};
use goat2_contracts::limits::CARD_TITLE_MAX_CHARS;
use goat2_contracts::{
    MachineRef, ProjectId, THREAD_SEARCH_HOSTS_MAX, THREAD_SEARCH_KINDS_MAX,
    THREAD_SEARCH_PROJECT_IDS_MAX, THREAD_SEARCH_QUERY_MAX_CHARS, ThreadId, ThreadKind,
    ThreadSearchSource, ThreadStatus, UnavailableSearchHost, UnavailableSearchHostReason,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio_tungstenite::tungstenite::Message;

use super::rules::MATCH_SCAN_LIMIT;
use super::{
    Progress, SearchIndex, SearchMatch, SearchRequest, SearchResult, SearchResults, parse_us,
    run_search,
};
use crate::remote_links::{HelloCheck, HelloError, read_hello, ws_config};
use crate::ws::peer::{MESH_CAP_SEARCH_THREADS, PEER_SEARCH_PATH};

/// Default per-peer search timeout so slow or unreachable machines never stall callers.
pub const DEFAULT_PEER_SEARCH_TIMEOUT: Duration = Duration::from_secs(3);

/// Maximum number of peer hosts queried concurrently during a single federated search.
pub const MAX_CONCURRENT_PEER_SEARCHES: usize = 8;

/// Maximum number of remote peer hosts queried in a single full federated search
/// (matches GOAT 1 `ThreadSearchMcpService.ts:318`).
pub const MAX_FEDERATED_PEERS: usize = 16;

/// Minimum candidate window requested from each host during federated fan-out so global ranking,
/// deduplication, and total counts remain accurate across machines.
const FEDERATED_MIN_FETCH: usize = 200;

/// Maximum `exclude` entries accepted on a peer search wire request.
pub const PEER_SEARCH_MAX_EXCLUDE: usize = 500;

/// How long an unsupported peer (lacking `search_threads/1` or returning 404 on `/mesh/search`)
/// is cached before probing it again.
pub const UNSUPPORTED_PEER_TTL: Duration = Duration::from_secs(60);

fn is_false(v: &bool) -> bool {
    !*v
}

/// Wire request sent over `/mesh/search` after `mesh_hello`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSearchRequest {
    pub query: String,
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
}

impl PeerSearchRequest {
    /// Builds a bounded wire request from an internal [`SearchRequest`].
    pub fn from_search_request(req: &SearchRequest, fetch_limit: usize) -> Self {
        Self {
            query: req
                .query
                .chars()
                .take(THREAD_SEARCH_QUERY_MAX_CHARS)
                .collect(),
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
        }
    }

    /// Validates incoming wire bounds and converts into a local-only [`SearchRequest`] with
    /// `offset = 0`.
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

/// Identity of a connected peer machine eligible for federated thread search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerDescriptor {
    pub peer_id: String,
    pub device_id: String,
    pub name: String,
}

/// Successful search output from one peer machine.
#[derive(Debug, Clone, PartialEq)]
pub struct PeerSearchOutput {
    pub peer_id: String,
    pub device_id: String,
    pub host_name: Option<String>,
    pub results: SearchResults,
}

/// Why a single peer search failed (degrades gracefully without failing local results).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PeerSearchError {
    #[error("peer search timed out")]
    Timeout,
    #[error("peer does not advertise thread search capability")]
    Unsupported,
    #[error("peer identity mismatch")]
    IdentityMismatch,
    #[error("peer search unavailable: {0}")]
    Unavailable(String),
}

/// Non-fatal warning recorded when a peer fails or times out during federated search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerSearchWarning {
    pub peer_id: String,
    pub device_id: String,
    pub reason: String,
}

/// Tunables for federated search fan-out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FederatedSearchOptions {
    pub peer_timeout: Duration,
    pub max_concurrency: usize,
    pub max_peers: usize,
}

impl Default for FederatedSearchOptions {
    fn default() -> Self {
        Self {
            peer_timeout: DEFAULT_PEER_SEARCH_TIMEOUT,
            max_concurrency: MAX_CONCURRENT_PEER_SEARCHES,
            max_peers: MAX_FEDERATED_PEERS,
        }
    }
}

/// Pins a resolved Pen peer strictly to the selected `PeerDescriptor` so a departing peer can
/// never fall back through `PenLinks::resolve_peer`'s display-name matching to a different machine.
fn matches_resolved_peer(
    peer: &PeerDescriptor,
    resolved_node_id: &str,
    expect_device: Option<&str>,
) -> bool {
    if resolved_node_id != peer.peer_id {
        return false;
    }
    if !peer.device_id.is_empty() && expect_device != Some(peer.device_id.as_str()) {
        return false;
    }
    true
}

/// Detailed federated search output including non-fatal peer degradation warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct FederatedSearchOutcome {
    pub results: SearchResults,
    pub warnings: Vec<PeerSearchWarning>,
}

/// Abstraction over remote peer search transport so tests can inject deterministic mock, slow,
/// failing, or duplicate-returning peers without real sockets.
#[async_trait]
pub trait PeerSearchClient: Send + Sync + 'static {
    /// Connected, identity-verified peer hosts eligible for fan-out right now.
    fn connected_peers(&self) -> Vec<PeerDescriptor>;

    /// Executes a local-only search on `peer`.
    async fn search_peer(
        &self,
        peer: &PeerDescriptor,
        req: SearchRequest,
    ) -> Result<PeerSearchOutput, PeerSearchError>;
}

/// Production [`PeerSearchClient`] backed by the host's live [`crate::pen_links::PenLinks`] mesh.
pub struct PenPeerSearchClient {
    pen_links: Arc<Mutex<Option<Arc<crate::pen_links::PenLinks>>>>,
    unsupported_peers: Arc<Mutex<HashMap<String, Instant>>>,
}

impl PenPeerSearchClient {
    pub fn new(pen_links: Arc<Mutex<Option<Arc<crate::pen_links::PenLinks>>>>) -> Self {
        Self {
            pen_links,
            unsupported_peers: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn is_cached_unsupported(&self, peer_id: &str) -> bool {
        let mut cache = self
            .unsupported_peers
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some(&recorded_at) = cache.get(peer_id) else {
            return false;
        };
        if recorded_at.elapsed() < UNSUPPORTED_PEER_TTL {
            true
        } else {
            cache.remove(peer_id);
            false
        }
    }

    fn mark_unsupported(&self, peer_id: &str) {
        let mut cache = self
            .unsupported_peers
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        cache.insert(peer_id.to_owned(), Instant::now());
    }
}

#[async_trait]
impl PeerSearchClient for PenPeerSearchClient {
    fn connected_peers(&self) -> Vec<PeerDescriptor> {
        let Some(links) = self
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        else {
            return Vec::new();
        };
        links
            .bound_members()
            .into_iter()
            .filter(|(pen_node_id, _, _)| links.resolve_peer(pen_node_id).is_some())
            .map(|(peer_id, device_id, name)| PeerDescriptor {
                peer_id,
                device_id,
                name,
            })
            .collect()
    }

    async fn search_peer(
        &self,
        peer: &PeerDescriptor,
        req: SearchRequest,
    ) -> Result<PeerSearchOutput, PeerSearchError> {
        if self.is_cached_unsupported(&peer.peer_id) {
            return Err(PeerSearchError::Unsupported);
        }

        let resolved = {
            let guard = self.pen_links.lock().unwrap_or_else(|p| p.into_inner());
            guard
                .as_ref()
                .and_then(|links| links.resolve_peer(&peer.peer_id))
                .filter(|resolved| {
                    matches_resolved_peer(
                        peer,
                        &resolved.target.node_id,
                        resolved.expect_device.as_deref(),
                    )
                })
                .ok_or_else(|| PeerSearchError::Unavailable("peer is no longer connected".into()))?
        };

        let stream = resolved
            .transport
            .open(resolved.target.clone())
            .await
            .map_err(|err| PeerSearchError::Unavailable(err.to_string()))?;

        let uri = format!("ws://peer{PEER_SEARCH_PATH}");
        let (mut socket, _) =
            match tokio_tungstenite::client_async_with_config(uri, stream, Some(ws_config())).await
            {
                Ok(pair) => pair,
                Err(tokio_tungstenite::tungstenite::Error::Http(resp))
                    if matches!(resp.status().as_u16(), 404 | 501) =>
                {
                    self.mark_unsupported(&peer.peer_id);
                    return Err(PeerSearchError::Unsupported);
                }
                Err(err) => return Err(PeerSearchError::Unavailable(err.to_string())),
            };

        let check = HelloCheck {
            expect_device: resolved.expect_device.clone(),
        };
        let hello = match read_hello(&mut socket, &check).await {
            Ok(hello) => hello,
            Err(HelloError::Identity) => {
                let _ = socket.close(None).await;
                return Err(PeerSearchError::IdentityMismatch);
            }
            Err(err) => {
                let _ = socket.close(None).await;
                return Err(PeerSearchError::Unavailable(err.to_string()));
            }
        };

        if !hello
            .hello
            .capabilities
            .iter()
            .any(|cap| cap == MESH_CAP_SEARCH_THREADS)
        {
            self.mark_unsupported(&peer.peer_id);
            let _ = socket.close(None).await;
            return Err(PeerSearchError::Unsupported);
        }

        let wire_req = PeerSearchRequest::from_search_request(&req, req.limit);
        let req_text = serde_json::to_string(&wire_req)
            .map_err(|err| PeerSearchError::Unavailable(err.to_string()))?;
        socket
            .send(Message::Text(req_text.into()))
            .await
            .map_err(|err| PeerSearchError::Unavailable(err.to_string()))?;

        let response_text = loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => break text,
                Some(Ok(Message::Ping(payload))) => {
                    let _ = socket.send(Message::Pong(payload)).await;
                }
                Some(Ok(Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) | None => {
                    return Err(PeerSearchError::Unavailable(
                        "peer closed stream before returning search results".into(),
                    ));
                }
                Some(Ok(_)) => continue,
                Some(Err(err)) => {
                    return Err(PeerSearchError::Unavailable(err.to_string()));
                }
            }
        };
        let _ = socket.close(None).await;

        let response: PeerSearchResponse = serde_json::from_str(&response_text).map_err(|_| {
            PeerSearchError::Unavailable("peer returned unreadable search payload".into())
        })?;

        if let (Some(expected), Some(machine)) = (&resolved.expect_device, &response.machine)
            && machine.node_id != *expected
        {
            return Err(PeerSearchError::IdentityMismatch);
        }

        if !response.ok {
            return Err(PeerSearchError::Unavailable(
                response
                    .error
                    .unwrap_or_else(|| "peer search returned an error".into()),
            ));
        }

        let host_name = response
            .machine
            .as_ref()
            .map(|m| m.name.trim())
            .filter(|n| !n.is_empty())
            .map(str::to_owned);
        let payload = response.results.ok_or_else(|| {
            PeerSearchError::Unavailable("peer search response omitted results".into())
        })?;

        let host_id = if !peer.device_id.is_empty() {
            peer.device_id.clone()
        } else {
            peer.peer_id.clone()
        };
        let mut results = SearchResults::from(payload);
        for hit in &mut results.matches {
            hit.host = Some(host_id.clone());
            hit.host_name = host_name.clone();
        }

        Ok(PeerSearchOutput {
            peer_id: peer.peer_id.clone(),
            device_id: peer.device_id.clone(),
            host_name,
            results,
        })
    }
}

/// Runs thread search against `index` and any connected peers using default options.
///
/// When no peers are connected, this runs the exact single-machine local search path with zero
/// overhead or behavior changes.
pub async fn search_with_peers(
    index: Arc<SearchIndex>,
    peer_client: Option<Arc<dyn PeerSearchClient>>,
    req: SearchRequest,
) -> SearchResult<SearchResults> {
    let outcome =
        search_with_peers_options(index, peer_client, req, FederatedSearchOptions::default())
            .await?;
    for warning in &outcome.warnings {
        tracing::warn!(
            peer_id = %warning.peer_id,
            device_id = %warning.device_id,
            reason = %warning.reason,
            "federated thread search peer degraded"
        );
    }
    Ok(outcome.results)
}

async fn fanout_peers(
    client: Arc<dyn PeerSearchClient>,
    peers: Vec<PeerDescriptor>,
    fanout_req: SearchRequest,
    options: FederatedSearchOptions,
) -> Vec<(PeerDescriptor, Result<PeerSearchOutput, PeerSearchError>)> {
    let max_concurrency = options.max_concurrency.max(1);
    let semaphore = Arc::new(Semaphore::new(max_concurrency));
    // Bound total fan-out wall time across queued waves so many slow peers never exhaust the
    // caller's 15s command deadline before local/healthy results return.
    let overall_budget = options
        .peer_timeout
        .saturating_mul(2)
        .min(Duration::from_secs(10))
        .max(options.peer_timeout);
    let overall_deadline = tokio::time::Instant::now() + overall_budget;
    let mut peer_tasks = FuturesUnordered::new();
    for peer in peers {
        let client = client.clone();
        let sem = semaphore.clone();
        let peer_req = fanout_req.clone();
        let timeout = options.peer_timeout;
        peer_tasks.push(async move {
            let Ok(permit_res) =
                tokio::time::timeout_at(overall_deadline, sem.acquire_owned()).await
            else {
                return (peer, Err(PeerSearchError::Timeout));
            };
            let Ok(_permit) = permit_res else {
                return (
                    peer,
                    Err(PeerSearchError::Unavailable(
                        "peer search gate closed".into(),
                    )),
                );
            };
            let remaining = overall_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return (peer, Err(PeerSearchError::Timeout));
            }
            let effective_timeout = timeout.min(remaining);
            let res =
                match tokio::time::timeout(effective_timeout, client.search_peer(&peer, peer_req))
                    .await
                {
                    Ok(inner) => inner,
                    Err(_) => Err(PeerSearchError::Timeout),
                };
            (peer, res)
        });
    }
    let mut collected = Vec::new();
    while let Some(item) = peer_tasks.next().await {
        collected.push(item);
    }
    collected
}

/// Runs federated thread search and returns both merged [`SearchResults`] and per-peer warnings.
pub async fn search_with_peers_options(
    index: Arc<SearchIndex>,
    peer_client: Option<Arc<dyn PeerSearchClient>>,
    req: SearchRequest,
    options: FederatedSearchOptions,
) -> SearchResult<FederatedSearchOutcome> {
    let all_peers = peer_client
        .as_ref()
        .map(|client| client.connected_peers())
        .unwrap_or_default();

    // Targeted retry of specific failed remote peers (verdict 97): skip local index and healthy
    // peers so Retry queries ONLY the requested failed peers without duplicating or shifting
    // existing results.
    if let Some(target_hosts) = req.hosts.as_ref() {
        let mut unique_targets: Vec<String> = Vec::new();
        for raw in target_hosts {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !unique_targets.iter().any(|existing| existing == trimmed) {
                unique_targets.push(trimmed.to_owned());
            }
            if unique_targets.len() >= THREAD_SEARCH_HOSTS_MAX {
                break;
            }
        }

        let mut selected_peers: Vec<PeerDescriptor> = Vec::new();
        let mut offline_results: Vec<(PeerDescriptor, Result<PeerSearchOutput, PeerSearchError>)> =
            Vec::new();
        for target in unique_targets {
            if let Some(peer) = all_peers
                .iter()
                .find(|p| p.device_id == target || p.peer_id == target)
            {
                if !selected_peers
                    .iter()
                    .any(|p| p.device_id == peer.device_id && p.peer_id == peer.peer_id)
                {
                    selected_peers.push(peer.clone());
                }
            } else {
                offline_results.push((
                    PeerDescriptor {
                        peer_id: target.clone(),
                        device_id: target.clone(),
                        name: target,
                    },
                    Err(PeerSearchError::Unavailable("peer is offline".into())),
                ));
            }
        }

        let empty_local = SearchResults {
            matches: Vec::new(),
            total: 0,
            truncated: false,
            next_offset: None,
            index_complete: true,
            progress: None,
            peer_warnings: Vec::new(),
            unavailable_hosts: Vec::new(),
        };

        if selected_peers.is_empty() {
            return Ok(merge_federated_results(&req, empty_local, offline_results));
        }

        let client = peer_client.expect("selected_peers non-empty implies client is Some");
        let page_limit = req.limit.max(1);
        let fetch_limit = req
            .offset
            .saturating_add(page_limit)
            .clamp(FEDERATED_MIN_FETCH, MATCH_SCAN_LIMIT);
        let mut fanout_req = req.clone();
        fanout_req.offset = 0;
        fanout_req.limit = fetch_limit;
        fanout_req.hosts = None;

        let mut peer_results = offline_results;
        peer_results.extend(fanout_peers(client, selected_peers, fanout_req, options).await);
        return Ok(merge_federated_results(&req, empty_local, peer_results));
    }

    let mut peers = all_peers;

    // Fast path: preserve exact single-machine behavior when no peer hosts are connected.
    if peers.is_empty() {
        let local = run_search(index, req).await?;
        return Ok(FederatedSearchOutcome {
            results: local,
            warnings: Vec::new(),
        });
    }

    // Cap total remote peers queried in a single full federated search (matches GOAT 1 cap of 16)
    // and report any skipped peers as unavailable so callers know results may be incomplete.
    let max_peers = options.max_peers.max(1);
    let mut skipped_results: Vec<(PeerDescriptor, Result<PeerSearchOutput, PeerSearchError>)> =
        Vec::new();
    if peers.len() > max_peers {
        for skipped in peers.split_off(max_peers) {
            skipped_results.push((
                skipped,
                Err(PeerSearchError::Unavailable(
                    "peer skipped: federated search peer cap reached".into(),
                )),
            ));
        }
    }

    let client = peer_client.expect("peers non-empty implies client is Some");
    let page_limit = req.limit.max(1);
    let fetch_limit = req
        .offset
        .saturating_add(page_limit)
        .clamp(FEDERATED_MIN_FETCH, MATCH_SCAN_LIMIT);

    let mut fanout_req = req.clone();
    fanout_req.offset = 0;
    fanout_req.limit = fetch_limit;

    let local_fut = run_search(index, fanout_req.clone());
    let peers_fut = fanout_peers(client, peers, fanout_req, options);

    let (local_res, mut peer_results) = tokio::join!(local_fut, peers_fut);
    let local = local_res?;
    peer_results.extend(skipped_results);

    Ok(merge_federated_results(&req, local, peer_results))
}

#[derive(Debug, Clone)]
struct Candidate {
    hit: SearchMatch,
    is_local: bool,
    source_id: String,
    relevance: u8,
    source_subtier: u8,
    updated_us: i64,
}

fn relevance_tier(query: &str, m: &SearchMatch) -> u8 {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return 0;
    }
    let title = m.title.trim().to_ascii_lowercase();
    if title == q {
        3
    } else if title.starts_with(&q) {
        2
    } else if title.contains(&q) || m.source == ThreadSearchSource::Title {
        1
    } else {
        0
    }
}

fn source_subtier(source: &ThreadSearchSource) -> u8 {
    match source {
        ThreadSearchSource::Title => 2,
        ThreadSearchSource::User => 1,
        ThreadSearchSource::Assistant | ThreadSearchSource::Unknown(_) => 0,
    }
}

fn make_candidate(query: &str, hit: SearchMatch, is_local: bool, source_id: String) -> Candidate {
    let relevance = relevance_tier(query, &hit);
    let subtier = source_subtier(&hit.source);
    let updated_us = parse_us(&hit.updated_at).unwrap_or(i64::MIN);
    Candidate {
        hit,
        is_local,
        source_id,
        relevance,
        source_subtier: subtier,
        updated_us,
    }
}

/// Chooses the better candidate when two hosts report the same `thread_id`:
/// freshest `updated_at` wins, then higher relevance tier, then higher source subtier, then local
/// over remote, then lexicographically smaller `source_id` for total determinism.
fn dedup_better(a: &Candidate, b: &Candidate) -> bool {
    let key_a = (
        a.updated_us,
        a.hit.updated_at.as_str(),
        a.relevance,
        a.source_subtier,
        a.is_local,
        std::cmp::Reverse(a.source_id.as_str()),
    );
    let key_b = (
        b.updated_us,
        b.hit.updated_at.as_str(),
        b.relevance,
        b.source_subtier,
        b.is_local,
        std::cmp::Reverse(b.source_id.as_str()),
    );
    key_a > key_b
}

/// Deterministic ranking across distinct threads:
/// exact title match / relevance boost descending, newest `updated_at` descending, source subtier
/// descending, and stable `thread_id` ascending tie-breaker.
fn compare_ranked(a: &Candidate, b: &Candidate) -> std::cmp::Ordering {
    b.relevance
        .cmp(&a.relevance)
        .then_with(|| b.updated_us.cmp(&a.updated_us))
        .then_with(|| b.hit.updated_at.cmp(&a.hit.updated_at))
        .then_with(|| b.source_subtier.cmp(&a.source_subtier))
        .then_with(|| a.hit.thread_id.as_str().cmp(b.hit.thread_id.as_str()))
}

fn merge_federated_results(
    req: &SearchRequest,
    local: SearchResults,
    peer_results: Vec<(PeerDescriptor, Result<PeerSearchOutput, PeerSearchError>)>,
) -> FederatedSearchOutcome {
    let mut warnings = Vec::new();
    let mut unavailable_hosts = Vec::new();
    let mut peer_truncated = false;
    let mut index_complete = local.index_complete;
    let mut progress_indexed = 0usize;
    let mut progress_total = 0usize;
    let mut has_progress = false;

    if let Some(p) = local.progress {
        has_progress = true;
        progress_indexed = progress_indexed.saturating_add(p.indexed);
        progress_total = progress_total.saturating_add(p.total);
    }

    let local_matches: Vec<SearchMatch> = local
        .matches
        .into_iter()
        .map(|mut hit| {
            hit.host = None;
            hit.host_name = None;
            hit
        })
        .collect();

    let mut peer_hits: Vec<(String, SearchMatch)> = Vec::new();
    for (peer, result) in peer_results {
        match result {
            Ok(output) => {
                if output.results.truncated || output.results.total > output.results.matches.len() {
                    peer_truncated = true;
                }
                if !output.results.index_complete {
                    index_complete = false;
                }
                if let Some(p) = output.results.progress {
                    has_progress = true;
                    progress_indexed = progress_indexed.saturating_add(p.indexed);
                    progress_total = progress_total.saturating_add(p.total);
                }
                let host_name = output
                    .host_name
                    .map(|n| n.trim().to_owned())
                    .filter(|n| !n.is_empty())
                    .or_else(|| {
                        (!peer.name.trim().is_empty()).then(|| peer.name.trim().to_owned())
                    });
                let host_id = if !output.device_id.is_empty() {
                    output.device_id
                } else {
                    output.peer_id
                };
                for mut hit in output.results.matches {
                    if let Some(allowed) = &req.kinds
                        && let Some(kind) = &hit.kind
                        && !allowed.contains(kind)
                    {
                        continue;
                    }
                    if req.exclude_side_chats && hit.side_chat == Some(true) {
                        continue;
                    }
                    hit.host = Some(host_id.clone());
                    hit.host_name = host_name.clone();
                    peer_hits.push((host_id.clone(), hit));
                }
            }
            Err(err) => {
                // An older peer that does not advertise search_threads/1 should not degrade local
                // index completeness; surface it via peer_warnings instead.
                if err != PeerSearchError::Unsupported {
                    index_complete = false;
                }
                let unavailable_reason = match &err {
                    PeerSearchError::Timeout => Some(UnavailableSearchHostReason::TimedOut),
                    PeerSearchError::Unavailable(_) | PeerSearchError::IdentityMismatch => {
                        Some(UnavailableSearchHostReason::Offline)
                    }
                    PeerSearchError::Unsupported => None,
                };
                if let Some(reason) = unavailable_reason {
                    let host = if !peer.device_id.is_empty() {
                        peer.device_id.clone()
                    } else {
                        peer.peer_id.clone()
                    };
                    let trimmed = peer.name.trim();
                    let raw_name = if trimmed.is_empty() {
                        host.as_str()
                    } else {
                        trimmed
                    };
                    let name: String = raw_name.chars().take(CARD_TITLE_MAX_CHARS).collect();
                    if !host.trim().is_empty() {
                        unavailable_hosts.push(UnavailableSearchHost { host, name, reason });
                    }
                }
                warnings.push(PeerSearchWarning {
                    peer_id: peer.peer_id,
                    device_id: peer.device_id,
                    reason: err.to_string(),
                });
            }
        }
    }

    // Keep warnings and unavailable hosts deterministically ordered.
    warnings.sort_by(|a, b| {
        a.device_id
            .cmp(&b.device_id)
            .then_with(|| a.peer_id.cmp(&b.peer_id))
    });
    unavailable_hosts.sort_by(|a, b| a.host.cmp(&b.host).then_with(|| a.name.cmp(&b.name)));
    unavailable_hosts.dedup_by(|a, b| a.host == b.host);
    unavailable_hosts.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.host.cmp(&b.host)));
    unavailable_hosts.truncate(THREAD_SEARCH_HOSTS_MAX);
    let peer_warnings: Vec<String> = warnings
        .iter()
        .map(|w| format!("{}: {}", w.device_id, w.reason))
        .collect();

    let limit = req.limit.max(1);
    let progress = (!index_complete && has_progress).then_some(Progress {
        indexed: progress_indexed,
        total: progress_total,
    });

    // When no peer returned any hits (all peers empty, skipped/unsupported, or timed out),
    // preserve the exact local hit ordering instead of re-sorting local results by relevance tier.
    if peer_hits.is_empty() {
        let total = local.total;
        let matches: Vec<SearchMatch> = local_matches
            .into_iter()
            .skip(req.offset)
            .take(limit)
            .collect();
        let next_offset = (req.offset.saturating_add(limit) < total).then_some(req.offset + limit);
        return FederatedSearchOutcome {
            results: SearchResults {
                matches,
                total,
                truncated: local.truncated || peer_truncated,
                next_offset,
                index_complete,
                progress,
                peer_warnings,
                unavailable_hosts,
            },
            warnings,
        };
    }

    let mut truncated = local.truncated || local.total > local_matches.len() || peer_truncated;
    let mut dedup: HashMap<String, Candidate> = HashMap::new();
    for hit in local_matches {
        let key = hit.thread_id.as_str().to_owned();
        let cand = make_candidate(&req.query, hit, true, String::new());
        match dedup.get(&key) {
            Some(existing) if !dedup_better(&cand, existing) => {}
            _ => {
                dedup.insert(key, cand);
            }
        }
    }

    for (host_id, hit) in peer_hits {
        let key = hit.thread_id.as_str().to_owned();
        let cand = make_candidate(&req.query, hit, false, host_id);
        match dedup.get(&key) {
            Some(existing) if !dedup_better(&cand, existing) => {}
            _ => {
                dedup.insert(key, cand);
            }
        }
    }

    let mut ranked: Vec<Candidate> = dedup.into_values().collect();
    ranked.sort_by(compare_ranked);

    if ranked.len() > MATCH_SCAN_LIMIT {
        truncated = true;
        ranked.truncate(MATCH_SCAN_LIMIT);
    }

    let total = ranked.len();
    let matches: Vec<SearchMatch> = ranked
        .into_iter()
        .skip(req.offset)
        .take(limit)
        .map(|c| c.hit)
        .collect();
    let next_offset = (req.offset.saturating_add(limit) < total).then_some(req.offset + limit);

    FederatedSearchOutcome {
        results: SearchResults {
            matches,
            total,
            truncated,
            next_offset,
            index_complete,
            progress,
            peer_warnings,
            unavailable_hosts,
        },
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::SearchingStore;
    use crate::store::{LaneAStore, ThreadStore};
    use goat2_contracts::{
        EngineConfig, FollowUpMode, ModelSelection, ProjectId, RuntimeMode, ThreadCreated,
        ThreadId, ThreadKind, ThreadStatus,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn make_hit(
        thread_id: &str,
        title: &str,
        updated_at: &str,
        source: ThreadSearchSource,
        snippet: &str,
    ) -> SearchMatch {
        let is_message = source != ThreadSearchSource::Title;
        SearchMatch {
            thread_id: ThreadId::from(thread_id),
            project_id: Some(ProjectId::new("proj-1")),
            title: title.to_owned(),
            status: ThreadStatus::Idle,
            updated_at: updated_at.to_owned(),
            archived: false,
            source,
            snippet: snippet.to_owned(),
            message_id: is_message.then(|| "m1".to_owned()),
            message_created_at: is_message.then(|| updated_at.to_owned()),
            run_id: None,
            kind: None,
            side_chat: None,
            host_name: None,
            host: None,
        }
    }

    fn seed_local_index(entries: &[(&str, &str, &str)]) -> (tempfile::TempDir, Arc<SearchIndex>) {
        let dir = tempfile::tempdir().unwrap();
        let (lane, _) = LaneAStore::open(dir.path()).unwrap();
        let index = SearchIndex::open(dir.path()).unwrap();
        let store = SearchingStore::new(Arc::new(lane), index.clone());
        index.catch_up(store.inner().as_ref()).unwrap();
        for (id, title, at) in entries {
            let tid = ThreadId::from(*id);
            store
                .create(
                    &tid,
                    ThreadCreated {
                        kind: ThreadKind::User,
                        title: (*title).to_owned(),
                        project_id: Some(ProjectId::new("proj-1")),
                        bot_id: None,
                        parent: None,
                        launched_by: None,
                        side_chat_of: None,
                        forked_from: None,
                        engine_ref: None,
                        workspace: None,
                        client_request_id: None,
                        request_hash: None,
                        engine: EngineConfig {
                            interaction_mode: None,
                            provider_instance_id: "codex".into(),
                            model_selection: ModelSelection {
                                instance_id: "codex".into(),
                                model: "m".into(),
                                options: None,
                            },
                            runtime_mode: RuntimeMode::FullAccess,
                            cwd: "/tmp".into(),
                        },
                        follow_up_mode: FollowUpMode::Steer,
                    },
                )
                .unwrap();
            // Pin deterministic timestamp in the local index row for reproducible ordering tests.
            let ms = crate::search::parse_ms(at).unwrap_or(0);
            let us = crate::search::parse_us(at).unwrap_or(0);
            let conn = crate::search::lock(&index.write);
            conn.execute(
                "UPDATE threads SET updated_at = ?1, updated_ms = ?2, updated_us = ?3 WHERE thread_id = ?4",
                rusqlite::params![*at, ms, us, *id],
            )
            .unwrap();
        }
        assert!(index.is_complete());
        (dir, index)
    }

    enum MockBehavior {
        Ok {
            delay: Duration,
            results: SearchResults,
        },
        Err {
            delay: Duration,
            error: PeerSearchError,
        },
    }

    struct MockPeerClient {
        peers: Vec<PeerDescriptor>,
        behaviors: HashMap<String, MockBehavior>,
        active: Arc<AtomicUsize>,
        peak_active: Arc<AtomicUsize>,
    }

    impl MockPeerClient {
        fn new(entries: Vec<(PeerDescriptor, MockBehavior)>) -> Self {
            let mut peers = Vec::new();
            let mut behaviors = HashMap::new();
            for (desc, behavior) in entries {
                behaviors.insert(desc.peer_id.clone(), behavior);
                peers.push(desc);
            }
            Self {
                peers,
                behaviors,
                active: Arc::new(AtomicUsize::new(0)),
                peak_active: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    #[async_trait]
    impl PeerSearchClient for MockPeerClient {
        fn connected_peers(&self) -> Vec<PeerDescriptor> {
            self.peers.clone()
        }

        async fn search_peer(
            &self,
            peer: &PeerDescriptor,
            _req: SearchRequest,
        ) -> Result<PeerSearchOutput, PeerSearchError> {
            let cur = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak_active.fetch_max(cur, Ordering::SeqCst);
            let result = match self.behaviors.get(&peer.peer_id) {
                Some(MockBehavior::Ok { delay, results }) => {
                    if !delay.is_zero() {
                        tokio::time::sleep(*delay).await;
                    }
                    Ok(PeerSearchOutput {
                        peer_id: peer.peer_id.clone(),
                        device_id: peer.device_id.clone(),
                        host_name: None,
                        results: results.clone(),
                    })
                }
                Some(MockBehavior::Err { delay, error }) => {
                    if !delay.is_zero() {
                        tokio::time::sleep(*delay).await;
                    }
                    Err(error.clone())
                }
                None => Err(PeerSearchError::Unavailable("missing mock".into())),
            };
            self.active.fetch_sub(1, Ordering::SeqCst);
            result
        }
    }

    #[tokio::test]
    async fn multi_peer_fanout_ranks_deterministically_and_paginates() {
        let (_dir, index) = seed_local_index(&[
            ("local-msg", "Deploy notes", "2026-12-01T10:00:00Z"),
            ("local-exact", "deploy", "2026-12-01T08:00:00Z"),
        ]);

        let peer_a = PeerDescriptor {
            peer_id: "peer-a".into(),
            device_id: "dev-a".into(),
            name: "Mac Studio".into(),
        };
        let peer_b = PeerDescriptor {
            peer_id: "peer-b".into(),
            device_id: "dev-b".into(),
            name: "Linux Box".into(),
        };

        let client = Arc::new(MockPeerClient::new(vec![
            (
                peer_a,
                MockBehavior::Ok {
                    delay: Duration::from_millis(40),
                    results: SearchResults {
                        matches: vec![
                            make_hit(
                                "peer-a-prefix",
                                "deploy pipeline",
                                "2026-12-01T12:00:00Z",
                                ThreadSearchSource::Title,
                                "deploy pipeline",
                            ),
                            make_hit(
                                "peer-a-tie-b",
                                "deploy",
                                "2026-12-01T11:00:00Z",
                                ThreadSearchSource::Title,
                                "deploy",
                            ),
                        ],
                        total: 2,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                    },
                },
            ),
            (
                peer_b,
                MockBehavior::Ok {
                    delay: Duration::from_millis(40),
                    results: SearchResults {
                        matches: vec![
                            make_hit(
                                "peer-b-tie-a",
                                "deploy",
                                "2026-12-01T11:00:00Z",
                                ThreadSearchSource::Title,
                                "deploy",
                            ),
                            make_hit(
                                "peer-b-msg",
                                "Weekly sync",
                                "2026-12-01T15:00:00Z",
                                ThreadSearchSource::User,
                                "let us deploy soon",
                            ),
                        ],
                        total: 2,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                    },
                },
            ),
        ]));

        // Page 1: limit=3, offset=0.
        let req = SearchRequest {
            query: "deploy".into(),
            limit: 3,
            offset: 0,
            ..Default::default()
        };
        let page1 = search_with_peers_options(
            index.clone(),
            Some(client.clone()),
            req.clone(),
            FederatedSearchOptions::default(),
        )
        .await
        .unwrap();

        assert!(page1.warnings.is_empty());
        assert!(page1.results.index_complete);
        assert!(!page1.results.truncated);
        assert_eq!(page1.results.total, 6);
        assert_eq!(page1.results.next_offset, Some(3));
        // Exact title matches ("deploy") come first, newest first, with stable thread_id ASC tie-break:
        // 1. peer-a-tie-b (exact, 11:00) vs peer-b-tie-a (exact, 11:00) -> "peer-a-tie-b" < "peer-b-tie-a"
        // 3. local-exact (exact, 08:00)
        let page1_ids: Vec<&str> = page1
            .results
            .matches
            .iter()
            .map(|m| m.thread_id.as_str())
            .collect();
        assert_eq!(
            page1_ids,
            vec!["peer-a-tie-b", "peer-b-tie-a", "local-exact"]
        );
        let page1_hosts: Vec<Option<&str>> = page1
            .results
            .matches
            .iter()
            .map(|m| m.host.as_deref())
            .collect();
        assert_eq!(page1_hosts, vec![Some("dev-a"), Some("dev-b"), None]);
        assert_eq!(
            page1.results.matches[0].host_name.as_deref(),
            Some("Mac Studio")
        );
        assert_eq!(
            page1.results.matches[1].host_name.as_deref(),
            Some("Linux Box")
        );
        assert_eq!(page1.results.matches[2].host_name, None);
        assert!(
            client.peak_active.load(Ordering::SeqCst) >= 2,
            "peers should be queried concurrently"
        );

        // Page 2: limit=3, offset=3.
        let page2 = search_with_peers_options(
            index,
            Some(client),
            SearchRequest { offset: 3, ..req },
            FederatedSearchOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(page2.results.total, 6);
        assert_eq!(page2.results.next_offset, None);
        let page2_ids: Vec<&str> = page2
            .results
            .matches
            .iter()
            .map(|m| m.thread_id.as_str())
            .collect();
        // 4. peer-a-prefix ("deploy pipeline", prefix tier 2, 12:00)
        // 5. local-msg ("Deploy notes", prefix tier 2, 10:00)
        // 6. peer-b-msg (message match, tier 0, 15:00)
        assert_eq!(page2_ids, vec!["peer-a-prefix", "local-msg", "peer-b-msg"]);
    }

    #[test]
    fn peer_hit_metadata_round_trips_and_old_peers_are_accepted() {
        let mut original = make_hit(
            "peer",
            "deploy",
            "2026-12-01T12:00:00Z",
            ThreadSearchSource::Title,
            "deploy",
        );
        original.kind = Some(ThreadKind::Worker);
        original.side_chat = Some(true);
        let value = serde_json::to_value(PeerSearchHit::from(original)).unwrap();
        let decoded: SearchMatch = serde_json::from_value::<PeerSearchHit>(value.clone())
            .unwrap()
            .into();
        assert_eq!(decoded.kind, Some(ThreadKind::Worker));
        assert_eq!(decoded.side_chat, Some(true));
        let mut old = value;
        old.as_object_mut().unwrap().remove("kind");
        old.as_object_mut().unwrap().remove("sideChat");
        let decoded: SearchMatch = serde_json::from_value::<PeerSearchHit>(old).unwrap().into();
        assert_eq!(decoded.kind, None);
        assert_eq!(decoded.side_chat, None);

        let req = SearchRequest {
            query: "deploy".into(),
            kinds: Some(vec![ThreadKind::User]),
            exclude_side_chats: true,
            limit: 20,
            ..SearchRequest::default()
        };
        let wire = PeerSearchRequest::from_search_request(&req, 20);
        let wire_json = serde_json::to_value(&wire).unwrap();
        assert_eq!(wire_json["kinds"], serde_json::json!(["user"]));
        assert_eq!(wire_json["excludeSideChats"], serde_json::json!(true));
        let round_tripped = serde_json::from_value::<PeerSearchRequest>(wire_json)
            .unwrap()
            .into_local_request()
            .unwrap();
        assert_eq!(round_tripped.kinds, Some(vec![ThreadKind::User]));
        assert!(round_tripped.exclude_side_chats);
    }

    #[tokio::test]
    async fn deduplicates_duplicate_thread_ids_keeping_freshest_match() {
        let (_dir, index) =
            seed_local_index(&[("shared-thread", "release notes", "2026-12-01T10:00:00Z")]);

        let peer_stale = PeerDescriptor {
            peer_id: "peer-stale".into(),
            device_id: "dev-1".into(),
            name: "Stale".into(),
        };
        let peer_fresh = PeerDescriptor {
            peer_id: "peer-fresh".into(),
            device_id: "dev-2".into(),
            name: "Fresh".into(),
        };

        let client = Arc::new(MockPeerClient::new(vec![
            (
                peer_stale,
                MockBehavior::Ok {
                    delay: Duration::ZERO,
                    results: SearchResults {
                        matches: vec![make_hit(
                            "shared-thread",
                            "release notes old",
                            "2026-12-01T09:00:00Z",
                            ThreadSearchSource::Title,
                            "old snippet",
                        )],
                        total: 1,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                    },
                },
            ),
            (
                peer_fresh,
                MockBehavior::Ok {
                    delay: Duration::ZERO,
                    results: SearchResults {
                        matches: vec![make_hit(
                            "shared-thread",
                            "release notes newest",
                            "2026-12-01T14:00:00Z",
                            ThreadSearchSource::Title,
                            "newest snippet",
                        )],
                        total: 1,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                    },
                },
            ),
        ]));

        let outcome = search_with_peers_options(
            index,
            Some(client),
            SearchRequest {
                query: "release".into(),
                limit: 10,
                ..Default::default()
            },
            FederatedSearchOptions::default(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.results.total, 1);
        assert_eq!(outcome.results.matches.len(), 1);
        assert_eq!(
            outcome.results.matches[0].thread_id.as_str(),
            "shared-thread"
        );
        assert_eq!(outcome.results.matches[0].title, "release notes newest");
        assert_eq!(
            outcome.results.matches[0].updated_at,
            "2026-12-01T14:00:00Z"
        );
        assert_eq!(outcome.results.matches[0].host.as_deref(), Some("dev-2"));
    }

    #[tokio::test]
    async fn slow_peer_times_out_cleanly_while_local_and_fast_peer_succeed() {
        let (_dir, index) =
            seed_local_index(&[("local-1", "incident triage", "2026-12-01T10:00:00Z")]);

        let fast_peer = PeerDescriptor {
            peer_id: "fast".into(),
            device_id: "dev-fast".into(),
            name: "Fast".into(),
        };
        let slow_peer = PeerDescriptor {
            peer_id: "slow".into(),
            device_id: "dev-slow".into(),
            name: "Slow".into(),
        };

        let client = Arc::new(MockPeerClient::new(vec![
            (
                fast_peer,
                MockBehavior::Ok {
                    delay: Duration::from_millis(10),
                    results: SearchResults {
                        matches: vec![make_hit(
                            "fast-1",
                            "incident response",
                            "2026-12-01T12:00:00Z",
                            ThreadSearchSource::Title,
                            "incident response",
                        )],
                        total: 1,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                    },
                },
            ),
            (
                slow_peer,
                MockBehavior::Ok {
                    delay: Duration::from_secs(10),
                    results: SearchResults {
                        matches: vec![make_hit(
                            "slow-1",
                            "incident slow",
                            "2026-12-01T13:00:00Z",
                            ThreadSearchSource::Title,
                            "incident slow",
                        )],
                        total: 1,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                    },
                },
            ),
        ]));

        let started = std::time::Instant::now();
        let outcome = search_with_peers_options(
            index,
            Some(client),
            SearchRequest {
                query: "incident".into(),
                limit: 10,
                ..Default::default()
            },
            FederatedSearchOptions {
                peer_timeout: Duration::from_millis(120),
                max_concurrency: 4,
                max_peers: MAX_FEDERATED_PEERS,
            },
        )
        .await
        .unwrap();

        assert!(
            started.elapsed() < Duration::from_secs(2),
            "bounded peer timeout must prevent stalling"
        );
        let ids: Vec<&str> = outcome
            .results
            .matches
            .iter()
            .map(|m| m.thread_id.as_str())
            .collect();
        assert_eq!(ids, vec!["fast-1", "local-1"]);
        assert_eq!(outcome.results.total, 2);
        assert!(!outcome.results.index_complete);
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(outcome.warnings[0].peer_id, "slow");
        assert!(outcome.warnings[0].reason.contains("timed out"));
    }

    #[tokio::test]
    async fn failing_peer_degrades_gracefully_preserving_local_and_healthy_peer_results() {
        let (_dir, index) =
            seed_local_index(&[("local-ok", "benchmark report", "2026-12-01T10:00:00Z")]);

        let healthy = PeerDescriptor {
            peer_id: "healthy".into(),
            device_id: "dev-ok".into(),
            name: "Healthy".into(),
        };
        let failing = PeerDescriptor {
            peer_id: "failing".into(),
            device_id: "dev-err".into(),
            name: "Broken".into(),
        };

        let client = Arc::new(MockPeerClient::new(vec![
            (
                healthy,
                MockBehavior::Ok {
                    delay: Duration::ZERO,
                    results: SearchResults {
                        matches: vec![make_hit(
                            "peer-ok",
                            "benchmark suite",
                            "2026-12-01T11:00:00Z",
                            ThreadSearchSource::Title,
                            "benchmark suite",
                        )],
                        total: 1,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                    },
                },
            ),
            (
                failing,
                MockBehavior::Err {
                    delay: Duration::ZERO,
                    error: PeerSearchError::Unavailable("connection reset".into()),
                },
            ),
        ]));

        let outcome = search_with_peers_options(
            index,
            Some(client),
            SearchRequest {
                query: "benchmark".into(),
                limit: 10,
                ..Default::default()
            },
            FederatedSearchOptions::default(),
        )
        .await
        .unwrap();

        assert_eq!(outcome.results.total, 2);
        assert!(!outcome.results.index_complete);
        let ids: Vec<&str> = outcome
            .results
            .matches
            .iter()
            .map(|m| m.thread_id.as_str())
            .collect();
        assert_eq!(ids, vec!["peer-ok", "local-ok"]);
        assert_eq!(outcome.warnings.len(), 1);
        assert_eq!(outcome.warnings[0].peer_id, "failing");
        assert!(outcome.warnings[0].reason.contains("connection reset"));
        assert_eq!(outcome.results.peer_warnings.len(), 1);
        assert!(outcome.results.peer_warnings[0].contains("dev-err"));
    }

    #[tokio::test]
    async fn unsupported_peer_preserves_index_complete_and_local_order() {
        // Local has a newer non-exact title and an older exact title; local SearchIndex orders
        // newest-first ("local-newer" then "local-exact"). When peers return no hits (e.g.
        // unsupported or empty), exact local ordering must be preserved and index_complete stays
        // true while peer_warnings records the unsupported peer.
        let (_dir, index) = seed_local_index(&[
            ("local-exact", "deploy", "2026-12-01T08:00:00Z"),
            ("local-newer", "deploy notes", "2026-12-01T12:00:00Z"),
        ]);

        let older_peer = PeerDescriptor {
            peer_id: "older-peer".into(),
            device_id: "dev-older".into(),
            name: "Older Host".into(),
        };
        let empty_peer = PeerDescriptor {
            peer_id: "empty-peer".into(),
            device_id: "dev-empty".into(),
            name: "Empty Host".into(),
        };

        let client = Arc::new(MockPeerClient::new(vec![
            (
                older_peer,
                MockBehavior::Err {
                    delay: Duration::ZERO,
                    error: PeerSearchError::Unsupported,
                },
            ),
            (
                empty_peer,
                MockBehavior::Ok {
                    delay: Duration::ZERO,
                    results: SearchResults {
                        matches: Vec::new(),
                        total: 0,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                    },
                },
            ),
        ]));

        let outcome = search_with_peers_options(
            index,
            Some(client),
            SearchRequest {
                query: "deploy".into(),
                limit: 10,
                ..Default::default()
            },
            FederatedSearchOptions::default(),
        )
        .await
        .unwrap();

        assert!(
            outcome.results.index_complete,
            "unsupported older peer must not flip local index_complete to false"
        );
        assert_eq!(outcome.results.peer_warnings.len(), 1);
        assert!(outcome.results.peer_warnings[0].contains("dev-older"));
        let ids: Vec<&str> = outcome
            .results
            .matches
            .iter()
            .map(|m| m.thread_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec!["local-newer", "local-exact"],
            "exact local newest-first order must be preserved when no peer returns hits"
        );
        assert!(outcome.results.matches.iter().all(|m| m.host.is_none()));
        assert!(
            outcome.results.unavailable_hosts.is_empty(),
            "unsupported older peer should not be reported as offline/timed_out"
        );
    }

    #[tokio::test]
    async fn partial_failure_surfaces_unavailable_hosts_and_targeted_retry_queries_only_failed_peers()
     {
        let (_dir, index) =
            seed_local_index(&[("local-1", "local deploy plan", "2026-12-01T10:00:00Z")]);

        let healthy_peer = PeerDescriptor {
            peer_id: "peer-healthy".into(),
            device_id: "dev-healthy".into(),
            name: "Mac Studio".into(),
        };
        let timeout_peer = PeerDescriptor {
            peer_id: "peer-slow".into(),
            device_id: "dev-slow".into(),
            name: "Linux Box".into(),
        };
        let offline_peer = PeerDescriptor {
            peer_id: "peer-off".into(),
            device_id: "dev-off".into(),
            name: "Mac Mini".into(),
        };

        let healthy_calls = Arc::new(AtomicUsize::new(0));
        let slow_calls = Arc::new(AtomicUsize::new(0));

        struct ScriptedPeerClient {
            peers: Vec<PeerDescriptor>,
            healthy_calls: Arc<AtomicUsize>,
            slow_calls: Arc<AtomicUsize>,
            slow_recovers_after: usize,
        }

        #[async_trait]
        impl PeerSearchClient for ScriptedPeerClient {
            fn connected_peers(&self) -> Vec<PeerDescriptor> {
                self.peers.clone()
            }

            async fn search_peer(
                &self,
                peer: &PeerDescriptor,
                _req: SearchRequest,
            ) -> Result<PeerSearchOutput, PeerSearchError> {
                if peer.device_id == "dev-healthy" {
                    self.healthy_calls.fetch_add(1, Ordering::SeqCst);
                    return Ok(PeerSearchOutput {
                        peer_id: peer.peer_id.clone(),
                        device_id: peer.device_id.clone(),
                        host_name: Some(peer.name.clone()),
                        results: SearchResults {
                            matches: vec![make_hit(
                                "remote-healthy",
                                "healthy deploy",
                                "2026-12-01T12:00:00Z",
                                ThreadSearchSource::Title,
                                "healthy deploy",
                            )],
                            total: 1,
                            truncated: false,
                            next_offset: None,
                            index_complete: true,
                            progress: None,
                            peer_warnings: Vec::new(),
                            unavailable_hosts: Vec::new(),
                        },
                    });
                }
                if peer.device_id == "dev-slow" {
                    let call = self.slow_calls.fetch_add(1, Ordering::SeqCst);
                    if call < self.slow_recovers_after {
                        return Err(PeerSearchError::Timeout);
                    }
                    return Ok(PeerSearchOutput {
                        peer_id: peer.peer_id.clone(),
                        device_id: peer.device_id.clone(),
                        host_name: Some(peer.name.clone()),
                        results: SearchResults {
                            matches: vec![make_hit(
                                "remote-recovered",
                                "recovered deploy",
                                "2026-12-01T13:00:00Z",
                                ThreadSearchSource::Title,
                                "recovered deploy",
                            )],
                            total: 1,
                            truncated: false,
                            next_offset: None,
                            index_complete: true,
                            progress: None,
                            peer_warnings: Vec::new(),
                            unavailable_hosts: Vec::new(),
                        },
                    });
                }
                Err(PeerSearchError::Unavailable("socket closed".into()))
            }
        }

        let client = Arc::new(ScriptedPeerClient {
            peers: vec![healthy_peer, timeout_peer, offline_peer],
            healthy_calls: healthy_calls.clone(),
            slow_calls: slow_calls.clone(),
            slow_recovers_after: 1,
        });

        // 1. Initial federated search returns local + healthy peer hits plus structured unavailable_hosts.
        let initial = search_with_peers_options(
            index.clone(),
            Some(client.clone()),
            SearchRequest {
                query: "deploy".into(),
                limit: 10,
                ..Default::default()
            },
            FederatedSearchOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(healthy_calls.load(Ordering::SeqCst), 1);
        assert_eq!(slow_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            initial.results.unavailable_hosts,
            vec![
                UnavailableSearchHost {
                    host: "dev-slow".into(),
                    name: "Linux Box".into(),
                    reason: UnavailableSearchHostReason::TimedOut,
                },
                UnavailableSearchHost {
                    host: "dev-off".into(),
                    name: "Mac Mini".into(),
                    reason: UnavailableSearchHostReason::Offline,
                },
            ]
        );
        let wire = crate::search::ws::results_wire(initial.results.clone());
        assert_eq!(
            wire.unavailable_hosts.as_ref().map(Vec::len),
            Some(2),
            "wire response must preserve unavailableHosts"
        );

        // 2. Targeted retry with `hosts` queries ONLY the failed peers (skips local + healthy peer).
        let retry = search_with_peers_options(
            index,
            Some(client),
            SearchRequest {
                query: "deploy".into(),
                hosts: Some(vec!["dev-slow".into(), "dev-off".into(), "dev-gone".into()]),
                limit: 10,
                ..Default::default()
            },
            FederatedSearchOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(
            healthy_calls.load(Ordering::SeqCst),
            1,
            "healthy peer must not be re-queried on targeted retry"
        );
        assert_eq!(slow_calls.load(Ordering::SeqCst), 2);
        let retry_ids: Vec<&str> = retry
            .results
            .matches
            .iter()
            .map(|m| m.thread_id.as_str())
            .collect();
        assert_eq!(
            retry_ids,
            vec!["remote-recovered"],
            "targeted retry must return only recovered peer matches and skip local index"
        );
        assert_eq!(
            retry.results.unavailable_hosts,
            vec![
                UnavailableSearchHost {
                    host: "dev-off".into(),
                    name: "Mac Mini".into(),
                    reason: UnavailableSearchHostReason::Offline,
                },
                UnavailableSearchHost {
                    host: "dev-gone".into(),
                    name: "dev-gone".into(),
                    reason: UnavailableSearchHostReason::Offline,
                },
            ]
        );
    }

    #[test]
    fn resolved_peer_pin_rejects_mismatched_node_or_device() {
        let peer = PeerDescriptor {
            peer_id: "pen-node-a".into(),
            device_id: "dev-a".into(),
            name: "Mac Studio".into(),
        };
        assert!(matches_resolved_peer(&peer, "pen-node-a", Some("dev-a")));
        // Departing peer whose Pen ID happens to match another peer's display name must be rejected.
        assert!(!matches_resolved_peer(&peer, "pen-node-b", Some("dev-a")));
        assert!(!matches_resolved_peer(&peer, "pen-node-a", Some("dev-b")));
        assert!(!matches_resolved_peer(&peer, "pen-node-a", None));

        // When descriptor has no device_id yet, node_id must still match exactly.
        let no_dev = PeerDescriptor {
            peer_id: "pen-node-a".into(),
            device_id: String::new(),
            name: "Mac Studio".into(),
        };
        assert!(matches_resolved_peer(&no_dev, "pen-node-a", Some("dev-a")));
        assert!(!matches_resolved_peer(&no_dev, "pen-node-b", Some("dev-a")));
    }

    #[tokio::test]
    async fn federated_search_caps_remote_peers_and_reports_skipped_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let index = SearchIndex::open(dir.path()).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let peers: Vec<PeerDescriptor> = (1..=5)
            .map(|idx| PeerDescriptor {
                peer_id: format!("peer-{idx}"),
                device_id: format!("dev-{idx}"),
                name: format!("Mac {idx}"),
            })
            .collect();

        struct CapPeerClient {
            peers: Vec<PeerDescriptor>,
            calls: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl PeerSearchClient for CapPeerClient {
            fn connected_peers(&self) -> Vec<PeerDescriptor> {
                self.peers.clone()
            }

            async fn search_peer(
                &self,
                peer: &PeerDescriptor,
                _req: SearchRequest,
            ) -> Result<PeerSearchOutput, PeerSearchError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(PeerSearchOutput {
                    peer_id: peer.peer_id.clone(),
                    device_id: peer.device_id.clone(),
                    host_name: Some(peer.name.clone()),
                    results: SearchResults {
                        matches: vec![make_hit(
                            &format!("thr-{}", peer.device_id),
                            &format!("Deploy {}", peer.name),
                            "2026-12-03T01:00:00Z",
                            ThreadSearchSource::Title,
                            &format!("Deploy {}", peer.name),
                        )],
                        total: 1,
                        truncated: false,
                        next_offset: None,
                        index_complete: true,
                        progress: None,
                        peer_warnings: Vec::new(),
                        unavailable_hosts: Vec::new(),
                    },
                })
            }
        }

        let client = Arc::new(CapPeerClient {
            peers,
            calls: calls.clone(),
        });
        let outcome = search_with_peers_options(
            index,
            Some(client),
            SearchRequest {
                query: "deploy".into(),
                limit: 10,
                ..Default::default()
            },
            FederatedSearchOptions {
                peer_timeout: Duration::from_secs(2),
                max_concurrency: 2,
                max_peers: 3,
            },
        )
        .await
        .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(outcome.results.matches.len(), 3);
        assert_eq!(
            outcome.results.unavailable_hosts,
            vec![
                UnavailableSearchHost {
                    host: "dev-4".into(),
                    name: "Mac 4".into(),
                    reason: UnavailableSearchHostReason::Offline,
                },
                UnavailableSearchHost {
                    host: "dev-5".into(),
                    name: "Mac 5".into(),
                    reason: UnavailableSearchHostReason::Offline,
                },
            ]
        );
    }
}
