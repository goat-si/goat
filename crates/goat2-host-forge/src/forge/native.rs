//! Native Rust forge providers behind one router (Forge-to-Rust Track B).
//!
//! Every credential-scoped forge call goes through [RouterForgeBackend], which sends it to the
//! native Rust backend of the admitted credential's provider. All seven providers are native; the
//! Node forge helper was removed in Track B Step 6B. `GOAT2_FORGE_NATIVE` (read once at host start,
//! production only) accepts only values that select every provider; a value that asks for the
//! removed helper, or any value the router does not understand, refuses every forge call until it
//! is fixed or unset (`native/selection.rs`).
//!
//! Provenance comments in this module that cite `helper*.rs`, `helper/*.rs`, `HelperBackend` or
//! `apps/forge-helper/**` name the retired Node forge helper and its Rust supervisor as they were at
//! 82fda87602 (the last commit before Step 6B removed them).
//!
//! Provider lanes add their backend in their own file under `native/providers/` and talk HTTP only
//! through [ForgeHttpClient], which holds the transport security rules. The contract replay harness
//! (`native/replay.rs`, tests only) proves a native backend answers like the retired helper did, from
//! its recorded answers.

mod http;
mod providers;
mod router;
mod selection;

#[cfg(test)]
pub(crate) mod replay;

#[cfg(test)]
pub(crate) fn github_test_backend(origin: &str) -> std::sync::Arc<dyn NativeForgeBackend> {
    providers::github_test_backend(origin)
}

#[cfg(test)]
mod fence_tests;
#[cfg(test)]
mod http_tests;
#[cfg(test)]
mod quota_tests;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod router_tests;
#[cfg(test)]
mod selection_tests;

pub use http::{
    DEFAULT_UNVERIFIED_COOLDOWN_MS, ForgeAuth, ForgeHttpClient, ForgeHttpConfig, ForgeHttpError,
    ForgeMethod, ForgeRequest, ForgeResponse, MAX_READ_RETRIES, QuotaGuard, QuotaHeaders,
    QuotaPermit, QuotaPriority, QuotaSnapshot, ResetKind, fenced, reserve_floor,
};
pub use router::{NativeContext, NativeForgeBackend, Route, RouterForgeBackend};
pub use selection::{FORGE_NATIVE_ENV, NativeConfigError, NativeProvider, NativeSelection};
