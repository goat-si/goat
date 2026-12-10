//! Local-only bounded revision history (`.history/<pageId>.jsonl`), day-grouped run ledger
//! (`.history/runs.jsonl`), 16 MiB global cap, 5-min external autosave coalescing, pinned
//! dream/revert pre-images, unified diffs, and 3-way reverse-merge revert helpers.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::DateTime;
use goat2_contracts::limits::{
    MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS, MEMORY_HISTORY_GLOBAL_MAX_BYTES,
};
use goat2_contracts::{
    MemoryHistoryEntry, MemoryHistoryRun, MemoryHistoryRunFileDiff, MemoryHistoryRunKind,
};
use serde::{Deserialize, Serialize};

use crate::MemoryError;
use crate::io::{atomic_remove, atomic_write, safe_read_to_string};
use crate::paths::{HISTORY_DIR, path_to_slug, resolve_no_symlinks};

mod cap;
mod diff;
mod records;
mod reverse_merge;
mod runs;
mod scrub;
#[allow(unused_imports, reason = "the parent re-exports what cap defines")]
pub use cap::*;
#[allow(unused_imports, reason = "the parent re-exports what diff defines")]
pub use diff::*;
#[allow(unused_imports, reason = "the parent re-exports what records defines")]
pub use records::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what reverse_merge defines"
)]
pub use reverse_merge::*;
#[allow(unused_imports, reason = "the parent re-exports what runs defines")]
pub use runs::*;
#[allow(unused_imports, reason = "the parent re-exports what scrub defines")]
pub use scrub::*;

pub const RUNS_LEDGER_FILE: &str = "runs.jsonl";

/// On-disk history record extending [`MemoryHistoryEntry`] with optional v2 metadata.
/// Backward-compatible with v1 JSONL lines (missing fields default to `false` / `None`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredHistoryRecord {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_revision: Option<String>,
    pub at: String,
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub content: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub autosave: bool,
    /// Start timestamp of an anchored autosave coalescing window so periodic edits every
    /// `< window` seconds emit a new snapshot once the anchored window elapses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_start_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl From<MemoryHistoryEntry> for StoredHistoryRecord {
    fn from(entry: MemoryHistoryEntry) -> Self {
        Self {
            revision: entry.revision,
            previous_revision: entry.previous_revision,
            at: entry.at,
            actor: entry.actor,
            source: entry.source,
            content: entry.content,
            pinned: false,
            autosave: false,
            window_start_at: None,
            path: None,
        }
    }
}

impl From<StoredHistoryRecord> for MemoryHistoryEntry {
    fn from(rec: StoredHistoryRecord) -> Self {
        Self {
            revision: rec.revision,
            previous_revision: rec.previous_revision,
            at: rec.at,
            actor: rec.actor,
            source: rec.source,
            content: rec.content,
        }
    }
}

/// Options controlling v2 per-page history appends.
#[derive(Debug, Clone, Copy)]
pub struct AppendHistoryOptions {
    pub pinned: bool,
    pub autosave: bool,
    pub coalesce_window_secs: u64,
    pub global_max_bytes: u64,
}

impl Default for AppendHistoryOptions {
    fn default() -> Self {
        Self {
            pinned: false,
            autosave: false,
            coalesce_window_secs: MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS,
            global_max_bytes: MEMORY_HISTORY_GLOBAL_MAX_BYTES,
        }
    }
}

/// Result of computing a unified diff and structured fact deltas between two Markdown versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputedDiff {
    pub unified_diff: String,
    pub facts_added: u32,
    pub facts_moved_to_history: u32,
    pub facts_removed: u32,
}

/// Outcome of a 3-way reverse merge (`base = after_run`, `ours = current`, `theirs = before_run`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReverseMergeOutcome {
    pub merged: String,
    pub had_later_edits: bool,
    pub had_conflicts: bool,
}

/// Legacy logical-path-keyed history file path (`.history/<pathSlug>.jsonl`).
pub fn history_rel_path(logical_path: &str) -> PathBuf {
    PathBuf::from(HISTORY_DIR).join(format!("{}.jsonl", path_to_slug(logical_path)))
}

/// Page-ID-keyed history file path (`.history/<pageId>.jsonl`).
pub fn history_rel_path_for_page_id(page_id: &str) -> PathBuf {
    let safe = sanitize_history_key(page_id);
    PathBuf::from(HISTORY_DIR).join(format!("{safe}.jsonl"))
}

/// Relative path to the day-grouped run ledger (`.history/runs.jsonl`).
pub fn runs_ledger_rel_path() -> PathBuf {
    PathBuf::from(HISTORY_DIR).join(RUNS_LEDGER_FILE)
}

fn sanitize_history_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_start_matches('.');
    if trimmed.is_empty() || trimmed == "runs" {
        format!("page_{}", path_to_slug(key))
    } else {
        trimmed.to_owned()
    }
}

// -----------------------------------------------------------------------------
// `.history/runs.jsonl` Day-Grouped Run Ledger
// -----------------------------------------------------------------------------

// -----------------------------------------------------------------------------
// Unified Diff & Fact Delta Computation (hides `updated:` frontmatter churn)
// -----------------------------------------------------------------------------

// -----------------------------------------------------------------------------
// 3-Way Reverse Merge (Non-Destructive 1-Click Revert)
// -----------------------------------------------------------------------------
