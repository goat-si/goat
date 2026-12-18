//! UniFFI megazord seam for `M1-H2` (Parity notification fatigue policy, dismiss sync & Live
//! Activity payloads).
//!
//! Disjoint lane ownership: `M1-H2` owns `crates/goat2-client-ffi/src/notifications_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_core::notifications::NotificationError;
