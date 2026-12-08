//! GOAT 2 host: the Pen 2 mesh glue, moved out of goat2-host (PART_HOT Wave 2 W2-mesh,
//! `docs/lanes/PART_HOT_W2.md`): Pen links, remote card links, remote update (coordinator and
//! dispatcher), paired phones, the raft control plane, the `list_refs` reader, the send-path trace,
//! the Pen-backed federated search client and the dream leader oracle. goat2-host re-exports each
//! module at its old path (`goat2_host::pen_links`, `::remote_links`, `::remote_update`,
//! `::remote_update_dispatch`, `::phones`, `::control_plane`, `::vcs_refs`,
//! `::search::federated::PenPeerSearchClient`, `::memory::dream`) and keeps the two pieces that name
//! its `Host` or `WsHost`: `remote_update_dispatch::router` and `vcs_refs::reply_for_host`.
//!
//! Files keep their goat2-host file names so every moved file is a git rename.

pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_diagnostics as diagnostics;
pub(crate) use goat2_host_kit::{http_guard, util};
pub(crate) use goat2_host_secrets as secrets;
mod remote_card_mirror;

/// Path aliases for the peer protocol the moved files name as `crate::ws` and `crate::ws::peer`
/// (the facade re-exports goat2-host-peer at those paths).
pub(crate) mod ws {
    pub(crate) use goat2_host_peer::overflow::OverflowTrigger;

    pub(crate) mod peer {
        pub(crate) use goat2_host_peer::access::PeerAccess;
        pub(crate) use goat2_host_peer::peer::*;
    }
}

/// `crate::pen_service::SERVICE` (the Pen service name) lives in goat2-host-peer (W2-boot).
pub(crate) mod pen_service {
    pub(crate) use goat2_host_peer::pen::SERVICE;
}

pub mod caller_authority;
pub mod control_plane;
pub mod pen_dial;
pub mod pen_links;
pub mod pen_node;
pub mod phones;
pub mod remote_links;
pub mod remote_update;
pub mod remote_update_dispatch;
pub mod send_trace;
pub mod vcs_refs;

/// The dream leader oracle (`HostDreamLeaderOracle`), next to the dreaming engine it re-exports from
/// goat2-host-memory; `crate::memory` names the rest of goat2-host-memory.
pub mod memory {
    pub(crate) use goat2_host_memory::*;

    pub mod dream;
}

/// The Pen-backed federated search client; the `PeerSearchClient` trait it implements stays in
/// goat2-host-search.
pub mod search {
    use goat2_host_search::{SearchRequest, SearchResults, federated};

    mod pen_peer;

    pub use pen_peer::PenPeerSearchClient;
}
