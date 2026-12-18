//! UniFFI megazord facade for `M1-G` Core Platform: deep links, preferences, and diagnostics.
//!
//! Disjoint lane ownership: `M1-G` owns `crates/goat2-client-ffi/src/core_platform_ffi.rs` and
//! `crates/goat2-client-ffi/src/core_platform_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).
//!
//! Invariants:
//! - Strictly synchronous UniFFI exports (no async futures).
//! - Panic-contained, lock-safe handles (`Mutex` poison maps to `FfiCorePlatformError::Poisoned`).
//! - Zero `unwrap()` / `expect()` in production code.

mod convert;
mod handles;
mod types;

#[cfg(test)]
mod tests;

pub use goat2_client_core::diagnostics::DiagnosticsError;
pub use goat2_client_core::links::DeepLinkError;
pub use goat2_client_core::preferences::PreferencesError;

pub use handles::{
    DeepLinkRouterHandle, DiagnosticsCollectorHandle, PreferencesStoreHandle, parse_deep_link_url,
    redact_diagnostic_text,
};
pub use types::{
    FfiAgentVisibilityScope, FfiAppLinkScheme, FfiBlockedLinkReason, FfiClientPreferences,
    FfiCorePlatformError, FfiDeepLinkTarget, FfiDiagnosticEntry, FfiDiagnosticField,
    FfiDiagnosticSeverity, FfiDispatchOutcome, FfiNotificationPrivacyMode, FfiParsedDeepLink,
    FfiPendingNavigation, FfiPendingNavigationSource, FfiThemePreference,
};
