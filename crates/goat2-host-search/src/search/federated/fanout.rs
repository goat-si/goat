//! Bounded concurrent peer search fan-out and targeted host retry orchestration.

use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use goat2_contracts::THREAD_SEARCH_HOSTS_MAX;
use tokio::sync::Semaphore;

use super::super::rules::MATCH_SCAN_LIMIT;
use super::super::{SearchIndex, SearchRequest, SearchResult, SearchResults, run_search};
use super::merge::merge_federated_results;
use super::{
    FEDERATED_MIN_FETCH, FederatedSearchOptions, FederatedSearchOutcome, PeerDescriptor,
    PeerSearchClient, PeerSearchError, PeerSearchOutput,
};

fn empty_search_results() -> SearchResults {
    SearchResults {
        matches: Vec::new(),
        total: 0,
        truncated: false,
        next_offset: None,
        index_complete: true,
        progress: None,
        peer_warnings: Vec::new(),
        unavailable_hosts: Vec::new(),
        local_only: false,
    }
}

fn prepare_fanout_request(req: &SearchRequest) -> SearchRequest {
    let page_limit = req.limit.max(1);
    let fetch_limit = req
        .offset
        .saturating_add(page_limit)
        .clamp(FEDERATED_MIN_FETCH, MATCH_SCAN_LIMIT);
    let mut fanout_req = req.clone();
    fanout_req.offset = 0;
    fanout_req.limit = fetch_limit;
    fanout_req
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

async fn search_targeted_hosts(
    peer_client: Option<Arc<dyn PeerSearchClient>>,
    all_peers: Vec<PeerDescriptor>,
    target_hosts: &[String],
    req: &SearchRequest,
    options: FederatedSearchOptions,
) -> FederatedSearchOutcome {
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

    let empty_local = empty_search_results();
    if selected_peers.is_empty() {
        return merge_federated_results(req, empty_local, offline_results);
    }

    let client = peer_client.expect("selected_peers non-empty implies client is Some");
    let mut fanout_req = prepare_fanout_request(req);
    fanout_req.hosts = None;

    let mut peer_results = offline_results;
    peer_results.extend(fanout_peers(client, selected_peers, fanout_req, options).await);
    merge_federated_results(req, empty_local, peer_results)
}

/// Runs federated thread search and returns both merged [`SearchResults`] and per-peer warnings.
pub async fn search_with_peers_options(
    index: Arc<SearchIndex>,
    peer_client: Option<Arc<dyn PeerSearchClient>>,
    req: SearchRequest,
    options: FederatedSearchOptions,
) -> SearchResult<FederatedSearchOutcome> {
    // Thread ids, message filters, several hits per thread and context do not fit the peer wire
    // (an older peer would answer a wider search): such a search reads this machine only, and a
    // retry of peers has nothing to retry.
    if req.local_only() {
        if req.hosts.is_some() {
            return Ok(FederatedSearchOutcome {
                results: empty_search_results(),
                warnings: Vec::new(),
            });
        }
        let peers_connected = peer_client
            .as_ref()
            .is_some_and(|client| !client.connected_peers().is_empty());
        let mut results = run_search(index, req).await?;
        results.local_only = peers_connected;
        return Ok(FederatedSearchOutcome {
            results,
            warnings: Vec::new(),
        });
    }
    let all_peers = peer_client
        .as_ref()
        .map(|client| client.connected_peers())
        .unwrap_or_default();

    // Targeted retry of specific failed remote peers (verdict 97): skip local index and healthy
    // peers so Retry queries ONLY the requested failed peers without duplicating or shifting
    // existing results.
    if let Some(target_hosts) = req.hosts.as_ref() {
        return Ok(
            search_targeted_hosts(peer_client, all_peers, target_hosts, &req, options).await,
        );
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
    let fanout_req = prepare_fanout_request(&req);

    let local_fut = run_search(index, fanout_req.clone());
    let peers_fut = fanout_peers(client, peers, fanout_req, options);

    let (local_res, mut peer_results) = tokio::join!(local_fut, peers_fut);
    let local = local_res?;
    peer_results.extend(skipped_results);

    Ok(merge_federated_results(&req, local, peer_results))
}
