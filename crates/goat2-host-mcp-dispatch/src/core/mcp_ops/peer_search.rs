//! `thread.search` with `host`: the search runs on one peer's index.

use std::sync::Arc;

use crate::core::Host;
use goat2_host_core::search::{SearchRequest, SearchResults, federated, rules};

/// `thread.search` with `host`: `req` (its `offset`/`limit` the caller's page) runs on that one
/// peer's index over `/mesh/search` (`search_threads/1`), whatever the federated fan-out
/// switch, and its matches name that machine. The peer is found among the bound Pen members by
/// node id, device id or name. Err is the `thread.search` error to answer.
pub async fn search_peer_threads(
    host: &Host,
    peer_host: &str,
    req: SearchRequest,
) -> Result<SearchResults, crate::api::SurfaceResult> {
    use crate::api::{ErrorCode, SurfaceResult};
    use federated::{DEFAULT_PEER_SEARCH_TIMEOUT, PeerSearchError, PenPeerSearchClient};
    let Some(index) = host.search_index().cloned() else {
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "search_unavailable",
            "Thread search is off on this host, so it cannot search another machine",
            false,
        ));
    };
    let client = index.peer_search_client().unwrap_or_else(|| {
        Arc::new(PenPeerSearchClient::new(host.pen_links_slot().clone()))
            as Arc<dyn federated::PeerSearchClient>
    });
    let Some(peer) = client
        .connected_peers()
        .into_iter()
        .find(|p| p.peer_id == peer_host || p.device_id == peer_host || p.name == peer_host)
    else {
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "peer_unavailable",
            format!("{peer_host} is not connected to this machine"),
            true,
        ));
    };
    let offset = req.offset;
    let page = req.limit.max(1);
    // The peer answers from its first match (no offset on the wire): ask for this page and one
    // more, so a next page is known, within the peer's scan limit.
    let mut wire = req;
    wire.offset = 0;
    wire.limit = offset
        .saturating_add(page)
        .saturating_add(1)
        .min(rules::MATCH_SCAN_LIMIT);
    wire.hosts = None;
    let output = match tokio::time::timeout(
        DEFAULT_PEER_SEARCH_TIMEOUT,
        client.search_peer(&peer, wire),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(PeerSearchError::Unsupported)) => {
            return Err(SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "remote_outdated",
                format!(
                    "Update GOAT 2 on {} to run this search of its threads from another machine",
                    peer.name
                ),
                false,
            ));
        }
        Ok(Err(PeerSearchError::IdentityMismatch)) => {
            return Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "peer_identity_mismatch",
                format!(
                    "{} did not prove it is the machine this host is bound to",
                    peer.name
                ),
                false,
            ));
        }
        Ok(Err(PeerSearchError::Timeout)) | Err(_) => {
            return Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "peer_timeout",
                format!("{} did not answer the search in time", peer.name),
                true,
            ));
        }
        Ok(Err(PeerSearchError::Unavailable(why))) => {
            return Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "peer_unavailable",
                format!("{} could not search: {why}", peer.name),
                true,
            ));
        }
    };
    let host_id = if output.device_id.is_empty() {
        output.peer_id.clone()
    } else {
        output.device_id.clone()
    };
    let host_name = output
        .host_name
        .clone()
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| peer.name.clone());
    let fetched = output.results.matches.len();
    let matches: Vec<_> = output
        .results
        .matches
        .into_iter()
        .skip(offset)
        .take(page)
        .map(|mut hit| {
            hit.host = Some(host_id.clone());
            hit.host_name = Some(host_name.clone());
            hit
        })
        .collect();
    let end = offset.saturating_add(matches.len());
    let next_offset = (fetched > end && end < rules::MATCH_SCAN_LIMIT).then_some(end);
    Ok(SearchResults {
        matches,
        total: output.results.total,
        truncated: output.results.truncated || fetched >= rules::MATCH_SCAN_LIMIT,
        next_offset,
        index_complete: output.results.index_complete,
        progress: output.results.progress,
        peer_warnings: Vec::new(),
        unavailable_hosts: Vec::new(),
        local_only: false,
    })
}
