//! UniFFI megazord seam for `M1-A` (`ConnectionSupervisorHandle` & catalog/governor orchestration).
//!
//! Disjoint lane ownership: `M1-A` owns `crates/goat2-client-ffi/src/supervisor_ffi.rs`.
//! Re-exported at the crate root via `pub use supervisor_ffi::*;` in `lib.rs`.

pub use goat2_client_core::supervisor::{MAX_ACTIVE_MOBILE_SOCKETS, SupervisorError};
