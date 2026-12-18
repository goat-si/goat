//! UniFFI megazord seam for `M1-G1` (MVP domains: diff/Git read & interactive PTY terminal).
//!
//! Disjoint lane ownership: `M1-G1` owns `crates/goat2-client-ffi/src/domains_mvp_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_core::domains::diff_read::DiffReadError;
pub use goat2_client_core::domains::terminal::TerminalDomainError;
