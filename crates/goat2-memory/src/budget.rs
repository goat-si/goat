//! Storage budget accounting and hard-cap enforcement.
//!
//! File budget: target 32 MiB, hard cap 64 MiB.
//! Growing writes over the hard cap are refused; shrinking writes (`new_bytes <= old_bytes`)
//! and `forget` operations are ALWAYS allowed.

use std::fs;
use std::path::Path;

use goat2_contracts::MemoryBudgetSnapshot;

use crate::MemoryError;
use crate::history::total_history_bytes;
use crate::paths::{INDEX_DIR, SYNC_DIR, resolve_no_symlinks};

/// Configurable budget thresholds (defaulting to production `goat2_contracts::limits`).
#[derive(Debug, Clone, Copy)]
pub struct BudgetLimits {
    pub files_target_bytes: u64,
    pub files_hard_bytes: u64,
    pub sync_journal_target_bytes: u64,
    pub sync_journal_hard_bytes: u64,
}

/// Computes total UTF-8 file bytes of all user-visible memory files under `root`
/// (excluding `.history/`, `.index/`, `.sync/`, and temp files `.tmp.*`).
pub fn total_memory_files_bytes(root: &Path) -> Result<u64, MemoryError> {
    if !root.exists() {
        return Ok(0);
    }
    walk_files_bytes(root, true)
}

fn walk_files_bytes(dir: &Path, is_root: bool) -> Result<u64, MemoryError> {
    let mut total: u64 = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if is_root && matches!(name, ".history" | ".index" | ".sync") {
                continue;
            }
            total = total.saturating_add(walk_files_bytes(&path, false)?);
        } else if meta.is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
}

/// Total on-disk bytes for `.index/` (including WAL/SHM).
pub fn total_index_bytes(root: &Path) -> Result<u64, MemoryError> {
    dir_bytes(root, INDEX_DIR)
}

/// Total on-disk bytes for `.sync/` (including WAL/SHM).
pub fn total_sync_dir_bytes(root: &Path) -> Result<u64, MemoryError> {
    dir_bytes(root, SYNC_DIR)
}

fn dir_bytes(root: &Path, sub: &str) -> Result<u64, MemoryError> {
    let dir = resolve_no_symlinks(root, Path::new(sub))?;
    if !dir.exists() {
        return Ok(0);
    }
    let mut total: u64 = 0;
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
}

/// Checks whether a write changing a file from `old_bytes` to `new_bytes` is allowed under `hard_bytes`.
/// Shrinking or same-size writes (`new_bytes <= old_bytes`) are ALWAYS allowed!
pub fn check_file_write_budget(
    root: &Path,
    old_bytes: u64,
    new_bytes: u64,
    hard_bytes: u64,
) -> Result<(), MemoryError> {
    if new_bytes <= old_bytes {
        return Ok(());
    }
    let current_total = total_memory_files_bytes(root)?;
    let delta = new_bytes - old_bytes;
    let projected = current_total.saturating_add(delta);
    if projected > hard_bytes {
        return Err(MemoryError::BudgetExceeded {
            current_bytes: current_total,
            projected_bytes: projected,
            hard_bytes,
        });
    }
    Ok(())
}

/// Builds a full `MemoryBudgetSnapshot`.
pub fn build_budget_snapshot(
    root: &Path,
    limits: BudgetLimits,
    sync_journal_bytes: u64,
    inbox_ops: u32,
    inbox_bytes: u64,
) -> Result<MemoryBudgetSnapshot, MemoryError> {
    let files_bytes = total_memory_files_bytes(root)?;
    let history_bytes = total_history_bytes(root)?;
    let index_bytes = total_index_bytes(root)?;
    let over_target = files_bytes > limits.files_target_bytes
        || sync_journal_bytes > limits.sync_journal_target_bytes;
    let over_hard_cap = files_bytes > limits.files_hard_bytes
        || sync_journal_bytes > limits.sync_journal_hard_bytes;

    Ok(MemoryBudgetSnapshot {
        files_bytes,
        files_target_bytes: limits.files_target_bytes,
        files_hard_bytes: limits.files_hard_bytes,
        history_bytes,
        index_bytes,
        sync_journal_bytes,
        sync_journal_target_bytes: limits.sync_journal_target_bytes,
        sync_journal_hard_bytes: limits.sync_journal_hard_bytes,
        inbox_ops,
        inbox_bytes,
        over_target,
        over_hard_cap,
    })
}
