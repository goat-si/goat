//! Native Rust forge providers behind one router (Forge-to-Rust Track B).
//!
//! Every credential-scoped forge call goes through [RouterForgeBackend]. By default it forwards
//! all of them to the forge helper child (`apps/forge-helper`), exactly as before. The
//! `GOAT2_FORGE_NATIVE` variable (read once at host start, production only) moves chosen
//! providers to native Rust backends: `all`, or a comma-separated list of provider slugs such as
//! `github,gitlab`. A provider moved to native never falls back to the helper, and a value the
//! router does not understand refuses every forge call until it is fixed or unset.
//!
//! Provider lanes add their backend in their own file under `native/providers/` and talk HTTP only
//! through [ForgeHttpClient], which holds the transport security rules. The contract replay harness
//! (`native/replay.rs`, tests only) proves a native backend answers like the helper did.

mod http;
mod providers;
mod router;
mod selection;

#[cfg(test)]
pub(crate) mod replay;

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
    QuotaPermit, QuotaPriority, QuotaSnapshot, ResetKind, reserve_floor,
};
pub use router::{NativeContext, NativeForgeBackend, Route, RouterForgeBackend};
pub use selection::{FORGE_NATIVE_ENV, NativeConfigError, NativeProvider, NativeSelection};
