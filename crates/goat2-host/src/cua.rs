//! Computer use (lane P3-U). Moved to goat2-host-cua (PART_HOT Wave 1c), with its glue files `desk` and
//! `desktop_apps` in goat2-host-core (PART_HOT Wave 2 W2-core); `crate::cua::...` and `goat2_host::cua::...`
//! keep resolving.

pub use goat2_host_core::cua::*;

/// The approval desk on the running `Host` (goat2-host-core). Its test that drives the WebSocket router
/// stays here.
pub mod desk {
    pub use goat2_host_core::cua::desk::*;

    #[cfg(test)]
    #[path = "host_tests.rs"]
    mod tests;
}
