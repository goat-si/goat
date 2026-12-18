//! UniFFI megazord seam for `M1-H1` (MVP deep links, push registration, preferences & diagnostics).
//!
//! Disjoint lane ownership: `M1-H1` owns `crates/goat2-client-ffi/src/core_platform_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_core::diagnostics::DiagnosticsError;
pub use goat2_client_core::links::DeepLinkError;
pub use goat2_client_core::preferences::PreferencesError;
