//! UniFFI megazord seam for `M1-A` (`ConnectionSupervisorHandle` & catalog/governor orchestration).
//!
//! Disjoint lane ownership: `M1-A` owns `crates/goat2-client-ffi/src/supervisor_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_core::supervisor::{MAX_ACTIVE_MOBILE_SOCKETS, SupervisorError};
