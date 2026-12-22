//! The host's search entry points: the `impl Host` block of `search/wrapper.rs`, which stays in
//! the facade (it reaches the host's `Inner`) when the rest of search moved to goat2-host-search
//! (PART_HOT Wave 1c).

use std::sync::Arc;

use super::{Progress, SearchError, SearchIndex, SearchRequest, SearchResult, SearchResults};

/// The host's search entry points (the MCP `thread.search` entry is to call [Self::search_threads]).
impl crate::core::Host {
    /// Serve searches from `index`. Set once, at start.
    pub fn set_search(&self, index: Arc<SearchIndex>) {
        if index.peer_search_client().is_none()
            && std::env::var("GOAT2_FEDERATED_SEARCH").ok().as_deref() == Some("1")
        {
            index.set_peer_search(Arc::new(super::federated::PenPeerSearchClient::new(
                self.inner.mesh.pen_links_slot().clone(),
            )));
        }
        let _ = self.inner.search.set(index);
    }

    pub fn search_index(&self) -> Option<&Arc<SearchIndex>> {
        self.inner.search.get()
    }

    /// Run a thread search across this host's index and connected peers; None when search is off.
    pub async fn search_threads(&self, req: SearchRequest) -> Option<SearchResult<SearchResults>> {
        let index = self.search_index()?.clone();
        let peers = index.peer_search_client();
        Some(super::federated::search_with_peers(index, peers, req).await)
    }

    /// Rebuild the index from the thread folders (maintenance, on demand); None when search is
    /// off.
    pub async fn rebuild_search(&self) -> Option<SearchResult<Progress>> {
        let index = self.search_index()?.clone();
        let store = self.store().clone();
        Some(
            tokio::task::spawn_blocking(move || index.rebuild(&*store))
                .await
                .unwrap_or_else(|e| Err(SearchError::Store(e.to_string()))),
        )
    }
}
