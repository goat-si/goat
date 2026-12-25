//! GOAT 2 host: engines and providers, moved out of goat2-host (PART_HOT Wave 1b, and
//! `engine/acp.rs` with `providers/mod.rs` in PART_HOT_W2 W2-engines;
//! `docs/structure/41_host_crates.md`). goat2-host re-exports each module at its old path
//! (`crate::engine::...`, `crate::providers::...`). `Providers` reaches the running host
//! through [ProvidersHost], which the facade's `Host` implements.

pub mod engine;
pub mod mcp_lazy;
pub mod providers;
mod providers_host;

pub use providers_host::{AuthSessionStopReport, AuthStopMode, ProvidersHost, SigninLink};

// Moved out of goat2-host: the old in-crate path `crate::util::...` keeps resolving.
pub(crate) use goat2_host_kit::util;
// The facade's `crate::skills` (goat2-host-skills), for `providers/mod.rs`.
pub(crate) use goat2_host_skills as skills;
