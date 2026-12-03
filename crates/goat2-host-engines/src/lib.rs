//! GOAT 2 host: engines and provider settings, moved out of goat2-host (PART_HOT Wave 1b,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports each module at its old path
//! (`crate::engine::...`, `crate::providers::{settings, usage_ledger}`).
//!
//! `engine/acp.rs` and `providers/mod.rs` stay in the facade: `Providers` takes the whole
//! `Host`, and the ACP wiring uses `ProviderInstance` and `RegistryAgents` from it.

pub mod engine;

/// The parts of the host's `providers` module that need no `Host`: instance settings, the
/// usage ledger and the per-cwd workspace inventories.
pub mod providers {
    pub mod settings;
    pub mod usage_ledger;
    pub mod workspace;
}

// Moved out of goat2-host: the old in-crate path `crate::util::...` keeps resolving.
pub(crate) use goat2_host_kit::util;
