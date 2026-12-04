//! Moved to goat2-host-search (PART_HOT Wave 1c); `crate::search::...` and `goat2_host::search::...`
//! keep resolving.
//!
//! Glue that needs the facade stays here: the `search_threads` WebSocket frame ([ws], served through
//! `WsHost`) and the host's search entry points (the `impl Host` block in `search/host.rs`). The
//! Pen-backed peer client moved to goat2-host-mesh (PART_HOT Wave 2 W2-mesh) and keeps its old path
//! [federated::PenPeerSearchClient].

pub use goat2_host_search::*;

mod host;
pub mod ws;

/// Federated thread search: the crate's fan-out and wire types plus the Pen-backed client from
/// goat2-host-mesh.
pub mod federated {
    pub use goat2_host_mesh::search::PenPeerSearchClient;
    pub use goat2_host_search::federated::*;
}

// Search tests that need the facade (the ws frame code), split out of the moved test files.
#[cfg(test)]
mod federated_host_tests;
#[cfg(test)]
mod host_tests;
