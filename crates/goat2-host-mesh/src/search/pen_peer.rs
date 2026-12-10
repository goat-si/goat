//! The production federated-search peer client over the host's Pen links: the part of
//! `search/federated.rs` that reaches `pen_links` and `remote_links`, which stayed in the facade when
//! the rest of search moved to goat2-host-search (PART_HOT Wave 1c) and moved to goat2-host-mesh in
//! Wave 2 W2-mesh. goat2-host re-exports it at its old path
//! `goat2_host::search::federated::PenPeerSearchClient`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use futures_util::SinkExt;
use futures_util::stream::StreamExt;
use tokio_tungstenite::tungstenite::Message;

use super::federated::{
    PeerDescriptor, PeerSearchClient, PeerSearchError, PeerSearchOutput, PeerSearchRequest,
    PeerSearchResponse, UNSUPPORTED_PEER_TTL,
};
use super::{SearchRequest, SearchResults};
use crate::remote_links::{HelloCheck, HelloError, read_hello, ws_config};
use crate::ws::peer::{MESH_CAP_SEARCH_THREADS, MESH_CAP_SEARCH_THREADS_SCOPED, PEER_SEARCH_PATH};

/// Whether a peer that advertised `capabilities` may be sent `req`: a plain search needs
/// `search_threads/1`; a scoped one ([SearchRequest::needs_scoped_peer]) also needs
/// `search_threads.scoped/1`, since an older peer would drop its fields and search wider.
fn peer_can_answer(req: &SearchRequest, capabilities: &[String]) -> bool {
    let has = |cap: &str| capabilities.iter().any(|c| c == cap);
    has(MESH_CAP_SEARCH_THREADS)
        && (!req.needs_scoped_peer() || has(MESH_CAP_SEARCH_THREADS_SCOPED))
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

        if !peer_can_answer(&req, &hello.hello.capabilities) {
            // A peer without search at all is skipped for a while; one that only lacks the scoped
            // fields still answers plain searches.
            if !hello
                .hello
                .capabilities
                .iter()
                .any(|cap| cap == MESH_CAP_SEARCH_THREADS)
            {
                self.mark_unsupported(&peer.peer_id);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scoped_search_goes_only_to_a_peer_with_the_scoped_capability() {
        let plain = SearchRequest {
            query: "petrel".into(),
            limit: 10,
            ..SearchRequest::default()
        };
        let scoped = SearchRequest {
            context: 1,
            ..plain.clone()
        };
        let older = vec![MESH_CAP_SEARCH_THREADS.to_owned()];
        let newer = vec![
            MESH_CAP_SEARCH_THREADS.to_owned(),
            MESH_CAP_SEARCH_THREADS_SCOPED.to_owned(),
        ];
        assert!(peer_can_answer(&plain, &older));
        assert!(!peer_can_answer(&scoped, &older));
        assert!(peer_can_answer(&scoped, &newer));
        assert!(!peer_can_answer(&plain, &[]));
        assert!(!peer_can_answer(
            &scoped,
            &[MESH_CAP_SEARCH_THREADS_SCOPED.to_owned()]
        ));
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
}
