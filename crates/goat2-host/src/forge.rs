//! Moved to goat2-host-forge (PART_HOT Wave 1c); `crate::forge::...` and `goat2_host::forge::...`
//! keep resolving.
//!
//! The WebSocket handlers (`forge/ws.rs`) name `WsHost`; core and the WebSocket router both call them, so they
//! moved to goat2-host-ports (PART_HOT Wave 2 W2-ports) and are re-exported here.

pub use goat2_host_forge::*;

pub use goat2_host_ports::forge::ws;
