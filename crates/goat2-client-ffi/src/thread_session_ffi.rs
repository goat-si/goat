//! UniFFI megazord seam for `M1-E` (`ThreadSessionHandle`, OPT-7 coalescing & memory pressure).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-ffi/src/thread_session_ffi.rs`.
//! Re-exported at the crate root via `pub use thread_session_ffi::*;` in `lib.rs`.

pub use goat2_client_core::activity::{
    ActivityError, DEFAULT_STREAM_COALESCE_MS, OFFSCREEN_BACKPRESSURE_MS,
};
