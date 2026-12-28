//! Moved to goat2-host-engines (PART_HOT_W2 W2-engines); `crate::providers::...` and
//! `goat2_host::providers::...` keep resolving. `Providers` reaches the host through
//! `goat2_host_engines::ProvidersHost`, which `Host` implements in `core/providers_host.rs`.

pub use goat2_host_engines::providers::*;

// Providers tests that build a whole `Host`, split out of `providers/mod.rs` when it moved.
#[cfg(test)]
mod harness_files_tests;
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod session_catalog_restart_tests;
