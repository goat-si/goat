//! UniFFI megazord seam for `M1-D` (`WorkspaceStoreHandle` & shell/bots/inbox/fleet/usage views).
//!
//! Disjoint lane ownership: `M1-D` owns `crates/goat2-client-ffi/src/workspace_ffi.rs`.
//! Re-exported at the crate root via `pub use workspace_ffi::*;` in `lib.rs`.

pub use goat2_client_core::workspace::WorkspaceError;
