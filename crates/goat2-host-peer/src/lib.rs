//! GOAT 2 host peer protocol: the peer router's protocol constants and wire types, the Pen-proved
//! caller, its capabilities and roles, the peer stream type, the `/mesh/rpc` wire protocol and peer
//! dialer abstraction, the closed peer panel-frame deserializer, the cards overflow trigger, the peer
//! gate [access::PeerAccess] with its [access::DrainSource] port, this host's `mesh_hello` and the
//! peer hello check ([hello]), and the Pen service name, channel and node ([pen]),
//! moved out of goat2-host (PART_HOT Wave 0b and Wave 2 W2-boot, `docs/structure/41_host_crates.md`).
//! goat2-host re-exports each item at its old path (`goat2_host::ws::peer::*`,
//! `goat2_host::ws::OverflowTrigger`, `goat2_host::mcp::remote_dispatch::*`,
//! `goat2_host::remote_links`, `goat2_host::pen_service`).

pub mod access;
pub mod audit;
pub mod board_wake;
/// Compressed card frames between two hosts.
pub mod cards_zstd;
pub mod client;
pub mod client_compression;
pub mod framing;
pub mod hello;
/// What a window reaches on another machine.
pub mod machine_surface;
pub mod overflow;
pub mod pairing_migration;
pub mod peer;
pub mod peer_mux;
pub mod pen;
pub mod pen_retry;
pub mod remote_panel;
pub mod remote_projects;
pub mod remote_settings;
pub mod remote_surface;
pub mod rpc;
pub mod teleport;
pub mod thread_commands;

// Alias so the moved code keeps its `crate::ws::remote_panel::...` and `crate::ws::peer::...` paths
// unchanged.
mod ws {
    pub(crate) use crate::{peer, remote_panel, remote_projects, remote_settings};
}
