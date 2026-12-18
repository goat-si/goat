//! Repository file tree browser, file reader, zip inspection, and file search controller (`M1-G2`).
//!
//! Disjoint lane ownership: `M1-G2` owns `crates/goat2-client-core/src/domains/files/**` and
//! `crates/goat2-client-ffi/src/domains_parity_ffi.rs`.

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Kind of entry returned in a repository file tree listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileEntryKind {
    File,
    Directory,
    Symlink,
}

/// Typed error surface for `M1-G2` filesystem domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FilesDomainError {
    #[error("path `{path}` is outside the workspace boundary")]
    PathOutsideWorkspace { path: String },
    #[error("file `{path}` exceeded read limit ({bytes} bytes)")]
    FileTooLarge { path: String, bytes: u64 },
    #[error(transparent)]
    Domain(#[from] DomainError),
}
