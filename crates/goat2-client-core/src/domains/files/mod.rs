//! Workspace file tree, lazy directory expansion cache, path normalization, line-slice preview,
//! and search/filter index store (`M1-H1`).
//!
//! Pure deterministic store reusable across Web/WASM, iOS, and Android.

mod path;
mod preview;
mod store;
#[cfg(test)]
mod tests;

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use path::{file_name, normalize_directory_path, normalize_workspace_path, parent_dir};
pub use store::FilesStore;

/// Default maximum UTF-8 bytes accepted for a cached file preview (`1 MiB`).
pub const DEFAULT_MAX_FILE_PREVIEW_BYTES: u64 = 1024 * 1024;
/// Default maximum number of lines returned in one line-range preview slice.
pub const DEFAULT_MAX_SLICE_LINES: u32 = 500;
/// Default maximum number of cached file previews retained in memory.
pub const DEFAULT_MAX_CACHED_PREVIEWS: usize = 32;
/// Overhead bytes charged per queued files change event during pull-drain batching.
pub const FILES_CHANGE_OVERHEAD_BYTES: u64 = 64;

/// Kind of entry returned in a repository file tree listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileEntryKind {
    File,
    Directory,
    Symlink,
}

/// Typed error surface for filesystem domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FilesDomainError {
    #[error("path `{path}` is outside the workspace boundary")]
    PathOutsideWorkspace { path: String },
    #[error("file `{path}` exceeded read limit ({bytes} bytes)")]
    FileTooLarge { path: String, bytes: u64 },
    #[error("file `{path}` is not cached")]
    FileNotFound { path: String },
    #[error("invalid line range {start_line}..={end_line}")]
    InvalidRange { start_line: u32, end_line: u32 },
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Input entry supplied by a host directory listing RPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTreeEntryInput {
    pub path: String,
    pub kind: FileEntryKind,
    pub size_bytes: Option<u64>,
    pub ignored: bool,
}

/// Normalized entry projected into the workspace file tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTreeEntry {
    pub path: String,
    pub name: String,
    pub kind: FileEntryKind,
    pub depth: u32,
    pub size_bytes: Option<u64>,
    pub ignored: bool,
    pub expanded: bool,
    pub loaded: bool,
}

/// Summary metadata for a cached file preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePreviewMeta {
    pub path: String,
    pub total_bytes: u64,
    pub total_lines: u32,
    pub is_binary: bool,
    pub truncated: bool,
}

/// One numbered line in a file preview slice (1-based `line_number`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileLine {
    pub line_number: u32,
    pub text: String,
}

/// Bounded 1-based inclusive line-range slice of a cached file preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileLineSlice {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub total_lines: u32,
    pub is_binary: bool,
    pub has_more: bool,
    pub lines: Vec<FileLine>,
}

/// Ranked search result from the in-memory workspace file index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchMatch {
    pub path: String,
    pub name: String,
    pub kind: FileEntryKind,
    pub score: u32,
}

/// Complete files-store snapshot for UI hydration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesSnapshot {
    pub revision: u64,
    pub cached_directory_count: u32,
    pub cached_preview_count: u32,
    pub visible_entries: Vec<FileTreeEntry>,
}

/// Incremental change emitted by [`FilesStore`] for pull-drain subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FilesChange {
    DirectoryLoaded {
        dir_path: String,
        entry_count: u32,
    },
    DirectoryExpansionChanged {
        dir_path: String,
        expanded: bool,
        needs_load: bool,
    },
    FilePreviewLoaded {
        path: String,
        total_lines: u32,
        is_binary: bool,
    },
    PathInvalidated {
        path: String,
    },
    StoreCleared,
}

impl FilesChange {
    pub(crate) fn byte_cost(&self) -> u64 {
        let extra = match self {
            Self::DirectoryLoaded { dir_path, .. }
            | Self::DirectoryExpansionChanged { dir_path, .. } => dir_path.len() as u64,
            Self::FilePreviewLoaded { path, .. } | Self::PathInvalidated { path } => {
                path.len() as u64
            }
            Self::StoreCleared => 0,
        };
        FILES_CHANGE_OVERHEAD_BYTES.saturating_add(extra)
    }
}

/// Byte-budgeted batch returned by [`FilesStore::drain_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FilesChange>,
    pub has_more: bool,
}
