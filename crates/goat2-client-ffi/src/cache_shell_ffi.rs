//! UniFFI megazord seam for `M1-C` (OPT-20 sibling shell store, FTS5 & legacy RN DB importer).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-ffi/src/cache_shell_ffi.rs`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

pub use goat2_client_cache::sibling_store::{
    CONVERSATION_SCHEMA_VERSION, SHELL_STORE_FILENAME, SiblingStoreLayout,
};
