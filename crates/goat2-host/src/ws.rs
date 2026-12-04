//! Moved to goat2-host-ws (PART_HOT Wave 2 W2-ws); `crate::ws::...` and `goat2_host::ws::...` keep
//! resolving.
//!
//! The functions that execute a peer's panel frame on this host take a whole `Host`; they are
//! goat2-host-core's [remote_panel] (split file, PART_HOT_W2 §3 rule 2, moved with core in W2-core). The ws
//! tests that need the facade (a whole `Host`, `server::require_open_files`, the control plane's
//! `MachineDrainRegistry`) are in `ws/host_tests.rs`, declared as `ws::tests` so they keep their names.

pub use goat2_host_ws::ws::*;

pub use goat2_host_core::ws::remote_panel;

#[cfg(test)]
#[path = "ws/host_tests.rs"]
mod tests;
