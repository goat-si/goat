//! UniFFI megazord seam for `M1-H2` (Parity notification fatigue policy, dismiss sync & Live
//! Activity payloads).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-ffi/src/notifications_ffi.rs`.
//! Re-exported at the crate root via `pub use notifications_ffi::*;` in `lib.rs`.

pub use goat2_client_core::notifications::NotificationError;
