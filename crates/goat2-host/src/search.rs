//! Moved to goat2-host-search (PART_HOT Wave 1c), with the host's search entry points in goat2-host-core
//! (PART_HOT Wave 2 W2-core); `crate::search::...` and `goat2_host::search::...` keep resolving. The
//! `search_threads` WebSocket frame ([ws], served through `WsHost`) is goat2-host-ws's.

pub use goat2_host_core::search::*;

pub use goat2_host_ws::search::ws;
