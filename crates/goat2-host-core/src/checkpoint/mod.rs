//! Moved to goat2-host-checkpoint (PART_HOT Wave 1a); `crate::checkpoint::...` keeps resolving.
//!
//! The glue that reads the thread store and resolves the thread's folder (`serve_diff`, `serve_patch`
//! and their `_in_cwd` forms) moved to goat2-host-ports (PART_HOT Wave 2 W2-ws): the WebSocket router,
//! the host's peer panel functions and core's tests all call it.

pub use goat2_host_ports::checkpoint::*;
