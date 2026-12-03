//! Moved to goat2-host-engines (PART_HOT Wave 1b); `crate::engine::...` and
//! `goat2_host::engine::...` keep resolving. `acp` stays here: it uses `ProviderInstance` and
//! `RegistryAgents` from the facade's `providers` module.

pub use goat2_host_engines::engine::*;

pub mod acp;
