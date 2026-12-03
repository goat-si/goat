//! Moved to goat2-host-search (PART_HOT Wave 1c); `crate::search::...` and `goat2_host::search::...`
//! keep resolving.
//!
//! Glue that needs the facade stays here: the `search_threads` WebSocket frame ([ws], served through
//! `WsHost`), the host's search entry points (the `impl Host` block in `search/host.rs`) and the
//! Pen-backed peer client (`search/pen_peer.rs`, at its old path [federated::PenPeerSearchClient]).

pub use goat2_host_search::*;

mod host;
mod pen_peer;
pub mod ws;

/// Federated thread search: the crate's fan-out and wire types plus the facade's Pen-backed client.
pub mod federated {
    pub use super::pen_peer::PenPeerSearchClient;
    pub use goat2_host_search::federated::*;
}

// Search tests that need the facade (the ws frame code), split out of the moved test files.
#[cfg(test)]
mod federated_host_tests;
#[cfg(test)]
mod host_tests;
