//! UniFFI megazord seam for `M1-G1` (MVP domains: diff/Git read & interactive PTY terminal).
//!
//! Disjoint lane ownership: `M1-G1` owns `crates/goat2-client-ffi/src/domains_mvp_ffi.rs`.
//! Re-exported at the crate root via `pub use domains_mvp_ffi::*;` in `lib.rs`.

pub use goat2_client_core::domains::diff_read::DiffReadError;
pub use goat2_client_core::domains::terminal::TerminalDomainError;
