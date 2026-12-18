//! UniFFI megazord seam for `M1-D` (`WorkspaceStoreHandle` & shell/bots/inbox/fleet/usage views).
//!
//! Disjoint lane ownership: `M1-D` owns `crates/goat2-client-ffi/src/workspace_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_core::workspace::WorkspaceError;
