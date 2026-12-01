//! Local-only per-file revision history stored in `.history/<pathSlug>.jsonl`.
//!
//! Bounded to at most `MEMORY_HISTORY_MAX_VERSIONS` (20) versions AND
//! `MEMORY_HISTORY_MAX_BYTES_PER_FILE` (512 KiB) per file, trimmed oldest-first.

use std::fs;
use std::path::{Path, PathBuf};

use goat2_contracts::MemoryHistoryEntry;

use crate::MemoryError;
use crate::io::{atomic_remove, atomic_write, safe_read_to_string};
use crate::paths::{HISTORY_DIR, path_to_slug, resolve_no_symlinks};

pub fn history_rel_path(logical_path: &str) -> PathBuf {
    PathBuf::from(HISTORY_DIR).join(format!("{}.jsonl", path_to_slug(logical_path)))
}

/// Reads all history entries for `logical_path` (oldest first).
pub fn read_history(
    root: &Path,
    logical_path: &str,
) -> Result<Vec<MemoryHistoryEntry>, MemoryError> {
    let rel = history_rel_path(logical_path);
    let Some(raw) = safe_read_to_string(root, &rel)? else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<MemoryHistoryEntry>(trimmed) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// Appends one history entry and trims oldest-first to stay within both `max_versions` and `max_bytes`.
pub fn append_history(
    root: &Path,
    logical_path: &str,
    entry: MemoryHistoryEntry,
    max_versions: usize,
    max_bytes: usize,
) -> Result<(), MemoryError> {
    let mut entries = read_history(root, logical_path)?;
    entries.push(entry);
    let (trimmed, serialized) = trim_entries(entries, max_versions, max_bytes);
    let rel = history_rel_path(logical_path);
    if trimmed.is_empty() {
        let _ = atomic_remove(root, &rel)?;
    } else {
        atomic_write(root, &rel, serialized.as_bytes())?;
    }
    Ok(())
}

/// Removes all history entries for `logical_path` matching `predicate`. Returns count removed.
pub fn scrub_file_history<F>(
    root: &Path,
    logical_path: &str,
    predicate: F,
) -> Result<u32, MemoryError>
where
    F: Fn(&MemoryHistoryEntry) -> bool,
{
    let rel = history_rel_path(logical_path);
    scrub_history_rel_file(root, &rel, &predicate)
}

/// Scrubs matching entries across every `.history/*.jsonl` file.
/// `file_match` receives the history filename stem (the path slug) and each entry.
pub fn scrub_all_history<F>(root: &Path, predicate: F) -> Result<u32, MemoryError>
where
    F: Fn(&str, &MemoryHistoryEntry) -> bool,
{
    let dir = resolve_no_symlinks(root, Path::new(HISTORY_DIR))?;
    if !dir.exists() {
        return Ok(0);
    }
    let mut total_scrubbed: u32 = 0;
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !name.ends_with(".jsonl") || name.starts_with('.') {
            continue;
        }
        let slug = name.trim_end_matches(".jsonl");
        let rel = PathBuf::from(HISTORY_DIR).join(name);
        let removed = scrub_history_rel_file(root, &rel, &|e| predicate(slug, e))?;
        total_scrubbed = total_scrubbed.saturating_add(removed);
    }
    Ok(total_scrubbed)
}

fn scrub_history_rel_file<F>(root: &Path, rel: &Path, predicate: &F) -> Result<u32, MemoryError>
where
    F: Fn(&MemoryHistoryEntry) -> bool,
{
    let Some(raw) = safe_read_to_string(root, rel)? else {
        return Ok(0);
    };
    let mut kept = Vec::new();
    let mut removed: u32 = 0;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<MemoryHistoryEntry>(trimmed) {
            Ok(item) => {
                if predicate(&item) {
                    removed = removed.saturating_add(1);
                } else {
                    kept.push(item);
                }
            }
            Err(_) => {
                // Drop corrupted lines during scrub.
                removed = removed.saturating_add(1);
            }
        }
    }
    if removed > 0 {
        if kept.is_empty() {
            let _ = atomic_remove(root, rel)?;
        } else {
            let serialized = serialize_entries(&kept);
            atomic_write(root, rel, serialized.as_bytes())?;
        }
    }
    Ok(removed)
}

/// Enforces history caps across every `.history/*.jsonl` file.
/// Returns `(trimmed_entries, reclaimed_bytes)`.
pub fn trim_all_history(
    root: &Path,
    max_versions: usize,
    max_bytes: usize,
) -> Result<(u32, u64), MemoryError> {
    let dir = resolve_no_symlinks(root, Path::new(HISTORY_DIR))?;
    if !dir.exists() {
        return Ok((0, 0));
    }
    let mut trimmed_entries: u32 = 0;
    let mut reclaimed_bytes: u64 = 0;

    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !name.ends_with(".jsonl") || name.starts_with('.') {
            continue;
        }
        let rel = PathBuf::from(HISTORY_DIR).join(name);
        let Some(raw) = safe_read_to_string(root, &rel)? else {
            continue;
        };
        let old_len = raw.len() as u64;
        let mut parsed = Vec::new();
        for line in raw.lines() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if let Ok(item) = serde_json::from_str::<MemoryHistoryEntry>(t) {
                parsed.push(item);
            }
        }
        let before_count = parsed.len();
        let (kept, serialized) = trim_entries(parsed, max_versions, max_bytes);
        let dropped = before_count.saturating_sub(kept.len());
        if dropped > 0 || (serialized.len() as u64) < old_len {
            if kept.is_empty() {
                let _ = atomic_remove(root, &rel)?;
                reclaimed_bytes = reclaimed_bytes.saturating_add(old_len);
            } else {
                atomic_write(root, &rel, serialized.as_bytes())?;
                reclaimed_bytes =
                    reclaimed_bytes.saturating_add(old_len.saturating_sub(serialized.len() as u64));
            }
            trimmed_entries = trimmed_entries.saturating_add(dropped as u32);
        }
    }

    Ok((trimmed_entries, reclaimed_bytes))
}

/// Total on-disk bytes across `.history/`.
pub fn total_history_bytes(root: &Path) -> Result<u64, MemoryError> {
    let dir = resolve_no_symlinks(root, Path::new(HISTORY_DIR))?;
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

fn trim_entries(
    mut entries: Vec<MemoryHistoryEntry>,
    max_versions: usize,
    max_bytes: usize,
) -> (Vec<MemoryHistoryEntry>, String) {
    if entries.len() > max_versions {
        let drop_n = entries.len() - max_versions;
        entries.drain(0..drop_n);
    }
    let mut lines: Vec<String> = entries
        .iter()
        .filter_map(|e| serde_json::to_string(e).ok())
        .collect();
    let mut total_bytes: usize = lines.iter().map(|l| l.len() + 1).sum();
    while total_bytes > max_bytes && !lines.is_empty() {
        let removed = lines.remove(0);
        entries.remove(0);
        total_bytes = total_bytes.saturating_sub(removed.len() + 1);
    }
    let mut out = String::with_capacity(total_bytes);
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    (entries, out)
}

fn serialize_entries(entries: &[MemoryHistoryEntry]) -> String {
    let mut out = String::new();
    for entry in entries {
        if let Ok(line) = serde_json::to_string(entry) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}
