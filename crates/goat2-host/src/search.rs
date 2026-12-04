//! Moved to goat2-host-search (PART_HOT Wave 1c); `crate::search::...` and `goat2_host::search::...`
//! keep resolving.
//!
//! Glue that needs the facade stays here: the host's search entry points (the `impl Host` block in
//! `search/host.rs`). The `search_threads` WebSocket frame ([ws], served through `WsHost`) moved to
//! goat2-host-ws with the router, and with it the search tests that use it (PART_HOT Wave 2 W2-ws). The
//! Pen-backed peer client moved to goat2-host-mesh (PART_HOT Wave 2 W2-mesh) and keeps its old path
//! [federated::PenPeerSearchClient].

pub use goat2_host_search::*;

mod host;
pub use goat2_host_ws::search::ws;

/// Federated thread search: the crate's fan-out and wire types plus the Pen-backed client from
/// goat2-host-mesh.
pub mod federated {
    pub use goat2_host_mesh::search::PenPeerSearchClient;
    pub use goat2_host_search::federated::*;
}
