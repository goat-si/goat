use super::*;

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

/// Scrubs matching entries across every per-page `.history/<pageId>.jsonl` file
/// (explicitly excluding `.history/runs.jsonl`, which is scrubbed via [`scrub_runs_ledger`]).
/// `predicate` receives the filename stem (`page_id` or legacy path slug) and each entry.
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
        if !name.ends_with(".jsonl") || name.starts_with('.') || name == RUNS_LEDGER_FILE {
            continue;
        }
        let key = name.trim_end_matches(".jsonl");
        let rel = PathBuf::from(HISTORY_DIR).join(name);
        let removed = scrub_history_rel_file(root, &rel, &|e| predicate(key, e))?;
        total_scrubbed = total_scrubbed.saturating_add(removed);
    }
    Ok(total_scrubbed)
}

/// Like [`scrub_all_history`] but exposes the full [`StoredHistoryRecord`] (including stored `path`).
pub fn scrub_all_history_records<F>(root: &Path, predicate: F) -> Result<u32, MemoryError>
where
    F: Fn(&str, &StoredHistoryRecord) -> bool,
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
        if !name.ends_with(".jsonl") || name.starts_with('.') || name == RUNS_LEDGER_FILE {
            continue;
        }
        let key = name.trim_end_matches(".jsonl");
        let rel = PathBuf::from(HISTORY_DIR).join(name);
        let removed = scrub_history_rel_records(root, &rel, &|rec| predicate(key, rec))?;
        total_scrubbed = total_scrubbed.saturating_add(removed);
    }
    Ok(total_scrubbed)
}

pub(super) fn scrub_history_rel_file<F>(
    root: &Path,
    rel: &Path,
    predicate: &F,
) -> Result<u32, MemoryError>
where
    F: Fn(&MemoryHistoryEntry) -> bool,
{
    scrub_history_rel_records(root, rel, &|rec| {
        let as_entry = MemoryHistoryEntry::from(rec.clone());
        predicate(&as_entry)
    })
}

pub(super) fn scrub_history_rel_records<F>(
    root: &Path,
    rel: &Path,
    predicate: &F,
) -> Result<u32, MemoryError>
where
    F: Fn(&StoredHistoryRecord) -> bool,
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
        match serde_json::from_str::<StoredHistoryRecord>(trimmed) {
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
            let serialized = serialize_records(&kept);
            atomic_write(root, rel, serialized.as_bytes())?;
        }
    }
    Ok(removed)
}
