//! UniFFI megazord seam for `M1-E` (`ThreadSessionHandle`, OPT-7 coalescing & memory pressure).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-ffi/src/thread_session_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_core::activity::{
    ActivityError, DEFAULT_STREAM_COALESCE_MS, OFFSCREEN_BACKPRESSURE_MS,
};
