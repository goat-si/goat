//! GOAT 2 host peer protocol: the peer router's protocol constants and wire types, the Pen-proved
//! caller, its capabilities and roles, the peer stream type, and the cards overflow trigger, moved
//! out of goat2-host (PART_HOT Wave 0b, `docs/structure/41_host_crates.md`). goat2-host re-exports
//! each item at its old path (`goat2_host::ws::peer::*`, `goat2_host::ws::OverflowTrigger`).

pub mod overflow;
pub mod peer;
