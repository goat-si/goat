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

mod approval_qr;
mod convert;
mod handles;
mod types;

#[cfg(test)]
mod tests;

pub use goat2_client_core::diagnostics::DiagnosticsError;
pub use goat2_client_core::links::DeepLinkError;
pub use goat2_client_core::preferences::PreferencesError;

pub use approval_qr::{
    FfiApprovalQrScan, FfiApprovalQrTarget, FfiApprovalTranscriptError, FfiMeshJoinApproveV1,
    FfiMeshJoinQrPayload, FfiTempWebGrantV1, FfiTempWebQrPayload,
    approval_mesh_join_approve_v1_transcript, approval_phone_bind_pair_v1_transcript,
    approval_phone_bind_session_v1_transcript, approval_temp_web_grant_v1_transcript,
    classify_approval_qr_payload,
};
pub use handles::{
    DeepLinkRouterHandle, DiagnosticsCollectorHandle, PreferencesStoreHandle, parse_deep_link_url,
    read_app_link, redact_diagnostic_text,
};
pub use types::{
    FfiAgentVisibilityScope, FfiAppLink, FfiAppLinkScheme, FfiBlockedLinkReason,
    FfiClientPreferences, FfiCorePlatformError, FfiDeepLinkPrompt, FfiDeepLinkTarget,
    FfiDiagnosticEntry, FfiDiagnosticField, FfiDiagnosticSeverity, FfiDispatchOutcome,
    FfiNotificationPrivacyMode, FfiParsedDeepLink, FfiPendingNavigation,
    FfiPendingNavigationSource, FfiRefusedPromptReason, FfiThemePreference,
};
