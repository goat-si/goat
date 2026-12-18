//! UniFFI megazord seam for `M1-C` (OPT-20 sibling shell store, FTS5 & legacy RN DB importer).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-ffi/src/cache_shell_ffi.rs`.
//! Re-exported at the crate root via `pub use cache_shell_ffi::*;` in `lib.rs`.

pub use goat2_client_cache::sibling_store::{
    CONVERSATION_SCHEMA_VERSION, SHELL_STORE_FILENAME, SiblingStoreLayout,
};
