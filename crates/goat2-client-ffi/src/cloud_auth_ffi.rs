//! UniFFI megazord seam for `M1-B` (`CloudAuthManagerHandle`, DPoP & relay tokens).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-ffi/src/cloud_auth_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_core::cloud_auth::CloudAuthError;
