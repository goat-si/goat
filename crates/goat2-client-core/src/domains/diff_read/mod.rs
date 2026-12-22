//! Read-only Git status and unified diff hunk domain store (`M1-H1`).
//!
//! Pure deterministic parser, file-tree summary projector, reviewed-file state, and
//! byte-budgeted change queue reusable across Web/WASM, iOS, and Android.

mod git_path;
mod parser;
mod store;
#[cfg(test)]
mod tests;

use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use parser::{parse_unified_diff, parse_unified_diff_truncated, syntax_hint_for_path};
pub use store::DiffReadStore;

/// Default total unified diff payload budget (`4 MiB`).
pub const DEFAULT_MAX_DIFF_TOTAL_BYTES: u64 = 4 * 1024 * 1024;
/// Default per-file diff byte budget before marking a file truncated (`256 KiB`).
pub const DEFAULT_MAX_DIFF_FILE_BYTES: u64 = 256 * 1024;
/// Default per-file parsed line budget before marking a file truncated.
pub const DEFAULT_MAX_DIFF_LINES_PER_FILE: u32 = 4_000;
/// Overhead bytes charged per queued diff change event during pull-drain batching.
pub const DIFF_CHANGE_OVERHEAD_BYTES: u64 = 64;

/// Scope selector for reading repository diffs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffScope {
    WorkingTree,
    Staged,
    BranchBase,
}

/// Typed error surface for `diff_read` domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DiffReadError {
    #[error("diff target `{path}` was not found")]
    FileNotFound { path: String },
    #[error("diff payload exceeded budget ({bytes} bytes, max {max_bytes})")]
    DiffTooLarge { bytes: u64, max_bytes: u64 },
    #[error("malformed unified diff: {reason}")]
    MalformedDiff { reason: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Configuration controlling unified diff parsing and truncation budgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffParseConfig {
    pub max_total_bytes: u64,
    pub max_file_bytes: u64,
    pub max_lines_per_file: u32,
}

impl Default for DiffParseConfig {
    fn default() -> Self {
        Self {
            max_total_bytes: DEFAULT_MAX_DIFF_TOTAL_BYTES,
            max_file_bytes: DEFAULT_MAX_DIFF_FILE_BYTES,
            max_lines_per_file: DEFAULT_MAX_DIFF_LINES_PER_FILE,
        }
    }
}

/// Change classification of a single file inside a unified diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Binary,
}

/// Classification of a single line inside a diff hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffLineKind {
    Context,
    Addition,
    Deletion,
    NoNewline,
}

/// One line inside a parsed unified diff hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub content: String,
}

/// One `@@ -old +new @@` hunk within a diffed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    pub header: String,
    pub heading: Option<String>,
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub lines: Vec<DiffLine>,
}

/// Lightweight file-tree summary row for a diffed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffFileSummary {
    pub path: String,
    pub old_path: Option<String>,
    pub status: DiffFileStatus,
    pub additions: u32,
    pub deletions: u32,
    pub is_binary: bool,
    pub is_truncated: bool,
    pub reviewed: bool,
    pub syntax_hint: String,
}

/// Full parsed diff projection for a single file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffFile {
    pub summary: DiffFileSummary,
    pub truncation_reason: Option<String>,
    pub hunks: Vec<DiffHunk>,
}

/// Scope-level diff snapshot suitable for initial view hydration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffSnapshot {
    pub scope: DiffScope,
    pub revision: u64,
    pub total_files: u32,
    pub reviewed_files: u32,
    pub total_additions: u32,
    pub total_deletions: u32,
    pub files: Vec<DiffFileSummary>,
}

/// Incremental change emitted by [`DiffReadStore`] for pull-drain subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiffChange {
    ScopeLoaded {
        scope: DiffScope,
        file_count: u32,
        total_additions: u32,
        total_deletions: u32,
    },
    FileReviewedChanged {
        scope: DiffScope,
        path: String,
        reviewed: bool,
    },
    ScopeCleared {
        scope: DiffScope,
    },
}

impl DiffChange {
    pub(crate) fn byte_cost(&self) -> u64 {
        let extra = match self {
            Self::ScopeLoaded { .. } | Self::ScopeCleared { .. } => 0,
            Self::FileReviewedChanged { path, .. } => path.len() as u64,
        };
        DIFF_CHANGE_OVERHEAD_BYTES.saturating_add(extra)
    }
}

/// Byte-budgeted batch returned by [`DiffReadStore::drain_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<DiffChange>,
    pub has_more: bool,
}
