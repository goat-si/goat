//! [RouterForgeBackend] routes each call to the admitted credential's native provider. All seven
//! providers must use [ForgeHttpClient] for HTTP to enforce transport security.
//!
//! Production reads `GOAT2_FORGE_NATIVE` once at startup. Only selections enabling all providers
//! work. Unknown values and requests for the retired Node helper block all calls until corrected
//! or unset (`native/selection.rs`).
//!
//! References to `helper*.rs`, `helper/*.rs`, `HelperBackend` and `apps/forge-helper/**` refer to
//! the helper and supervisor at 82fda87602. `native/replay.rs` checks parity against recorded
//! replies.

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
