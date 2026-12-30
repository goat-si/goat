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

mod fanout;
mod merge;
#[cfg(test)]
mod tests;
mod wire;

use std::time::Duration;

use async_trait::async_trait;

pub use super::peer_scope::{PeerSearchContext, PeerSearchContextLine};
use super::{SearchRequest, SearchResults};
pub use fanout::{search_with_peers, search_with_peers_options};
pub use wire::{
    PEER_SEARCH_MAX_EXCLUDE, PeerSearchHit, PeerSearchProgress, PeerSearchRequest,
    PeerSearchResponse, PeerSearchResultsPayload,
};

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

/// How long an unsupported peer (lacking `search_threads/1` or returning 404 on `/mesh/search`)
/// is cached before probing it again.
pub const UNSUPPORTED_PEER_TTL: Duration = Duration::from_secs(60);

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
