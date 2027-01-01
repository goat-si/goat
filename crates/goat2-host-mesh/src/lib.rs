//! GOAT 2 host: the Pen 2 mesh glue, moved out of goat2-host (PART_HOT Wave 2 W2-mesh,
//! `docs/lanes/PART_HOT_W2.md`): Pen links, remote card links, paired phones, the raft control
//! plane, the `list_refs` reader, the send-path trace,
//! the Pen-backed federated search client and the dream leader oracle. goat2-host re-exports each
//! module at its old path (`goat2_host::pen_links`, `::remote_links`, `::phones`,
//! `::control_plane`, `::vcs_refs`, `::search::federated::PenPeerSearchClient`, `::memory::dream`)
//! and keeps the piece that names its `Host` or `WsHost`: `vcs_refs::reply_for_host`.
//!
//! Files keep their goat2-host file names so every moved file is a git rename.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_diagnostics as diagnostics;
pub(crate) use goat2_host_kit::util;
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

pub mod account_join;
pub mod caller_authority;
pub mod chrome_relay;
pub mod code_join;
pub mod control_plane;
pub mod device_replacement;
pub mod identity;
pub mod machine_check;
pub mod machine_invite;
pub mod offline_trust;
pub mod pen_dial;
pub mod pen_lan;
pub mod pen_links;
pub mod pen_node;
pub mod pen_snapshot;
pub mod pen_supervisor;
pub mod phones;
pub mod qr_crypto;
pub mod remote_links;
pub mod remote_vault;
pub mod secret_intake;
pub mod secret_route;
pub mod send_trace;
pub mod tailnet;
pub mod temp_web_sessions;
pub mod vcs_refs;

/// The dream leader oracle (`HostDreamLeaderOracle`), next to the dreaming engine it re-exports from
/// goat2-host-memory; `crate::memory` names the rest of goat2-host-memory.
pub mod memory {
    pub(crate) use goat2_host_memory::*;

    pub mod dream;
    pub mod sync;
}

/// The Pen-backed federated search client; the `PeerSearchClient` trait it implements stays in
/// goat2-host-search.
pub mod search {
    use goat2_host_search::{SearchRequest, SearchResults, federated};

    mod pen_peer;

    pub use pen_peer::PenPeerSearchClient;
}
