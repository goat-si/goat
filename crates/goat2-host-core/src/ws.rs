//! The host half of goat2-host's `ws` module (PART_HOT Wave 2 W2-core): the functions that execute a peer's
//! panel frame on this host take a whole `Host` ([remote_panel], split file, PART_HOT_W2 §3 rule 2). What
//! core names besides them (`OverflowTrigger`, the peer types and snapshot builders, `Tagged`) lives in
//! goat2-host-ports and is re-exported here; the WebSocket router itself is goat2-host-ws, which goat2-host
//! re-exports at `goat2_host::ws` beside this half.

pub use goat2_host_ports::ws::*;

pub mod remote_panel;
pub mod remote_projects;
pub mod remote_settings;
pub mod remote_storage;
