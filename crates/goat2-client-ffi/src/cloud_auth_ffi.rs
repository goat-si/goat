//! UniFFI megazord seam for `M1-B` (`CloudAuthManagerHandle`, DPoP & relay tokens).
//!
//! Disjoint lane ownership: `M1-B` owns `crates/goat2-client-ffi/src/cloud_auth_ffi.rs`.
//! Re-exported at the crate root via `pub use cloud_auth_ffi::*;` in `lib.rs`.

pub use goat2_client_core::cloud_auth::CloudAuthError;
