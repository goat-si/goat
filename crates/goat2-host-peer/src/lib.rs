//! GOAT 2 host peer protocol: the peer router's protocol constants and wire types, the Pen-proved
//! caller, its capabilities and roles, the peer stream type, the `/mesh/rpc` wire protocol and peer
//! dialer abstraction, the closed peer panel-frame deserializer, and the cards overflow trigger,
//! moved out of goat2-host (PART_HOT Wave 0b, `docs/structure/41_host_crates.md`). goat2-host
//! re-exports each item at its old path (`goat2_host::ws::peer::*`, `goat2_host::ws::OverflowTrigger`,
//! `goat2_host::mcp::remote_dispatch::*`).

pub mod overflow;
pub mod peer;
pub mod remote_panel;
pub mod rpc;

// Alias so the moved code keeps its `crate::ws::remote_panel::...` paths unchanged.
mod ws {
    pub(crate) use crate::remote_panel;
}
