use super::*;

/// Enforces per-file history caps across every per-page `.history/*.jsonl` file AND the global
/// 16 MiB `.history/` cap. Returns `(trimmed_entries, reclaimed_bytes)`.
pub fn trim_all_history(
    root: &Path,
    max_versions: usize,
    max_bytes: usize,
) -> Result<(u32, u64), MemoryError> {
    trim_all_history_with_global_cap(
        root,
        max_versions,
        max_bytes,
        MEMORY_HISTORY_GLOBAL_MAX_BYTES,
    )
}

/// Enforces per-file caps and an explicit global `.history/` byte cap.
pub fn trim_all_history_with_global_cap(
    root: &Path,
    max_versions: usize,
    max_bytes: usize,
    global_max_bytes: u64,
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
        if !name.ends_with(".jsonl") || name.starts_with('.') || name == RUNS_LEDGER_FILE {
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
            if let Ok(item) = serde_json::from_str::<StoredHistoryRecord>(t) {
                parsed.push(item);
            }
        }
        let before_count = parsed.len();
        let (kept, serialized) = trim_records(parsed, max_versions, max_bytes);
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

    if global_max_bytes > 0 {
        let (global_trimmed, global_reclaimed) =
            enforce_global_history_cap(root, global_max_bytes)?;
        trimmed_entries = trimmed_entries.saturating_add(global_trimmed);
        reclaimed_bytes = reclaimed_bytes.saturating_add(global_reclaimed);
    }

    Ok((trimmed_entries, reclaimed_bytes))
}

/// Enforces the global `.history/` byte cap (16 MiB default).
/// Eviction order:
/// 1. Oldest unpinned per-page history records across all `.history/<pageId>.jsonl` files.
/// 2. Oldest runs in `.history/runs.jsonl`.
/// 3. Oldest pinned per-page history records (last resort only).
pub fn enforce_global_history_cap(
    root: &Path,
    max_global_bytes: u64,
) -> Result<(u32, u64), MemoryError> {
    let dir = resolve_no_symlinks(root, Path::new(HISTORY_DIR))?;
    if !dir.exists() {
        return Ok((0, 0));
    }

    let initial_bytes = total_history_bytes(root)?;
    if initial_bytes <= max_global_bytes {
        return Ok((0, 0));
    }

    // Load all per-page history files into memory so we can evict globally oldest-first
    // and write each touched file back at most once.
    struct PageHistoryFile {
        name: String,
        rel: PathBuf,
        records: Vec<StoredHistoryRecord>,
        lines: Vec<String>,
        bytes: u64,
        dirty: bool,
    }

    let mut page_files: Vec<PageHistoryFile> = Vec::new();
    let mut names = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !name.ends_with(".jsonl") || name.starts_with('.') || name == RUNS_LEDGER_FILE {
            continue;
        }
        names.push(name);
    }
    names.sort();

    for name in names {
        let rel = PathBuf::from(HISTORY_DIR).join(&name);
        let records = read_records_at(root, &rel)?;
        let lines: Vec<String> = records
            .iter()
            .filter_map(|r| serde_json::to_string(r).ok())
            .collect();
        let bytes: u64 = lines.iter().map(|l| l.len() as u64 + 1).sum();
        page_files.push(PageHistoryFile {
            name,
            rel,
            records,
            lines,
            bytes,
            dirty: false,
        });
    }

    let runs_rel = runs_ledger_rel_path();
    let mut runs = read_history_runs(root)?;
    let mut run_lines: Vec<String> = runs
        .iter()
        .filter_map(|r| serde_json::to_string(r).ok())
        .collect();
    let mut runs_bytes: u64 = run_lines.iter().map(|l| l.len() as u64 + 1).sum();
    let mut runs_dirty = false;

    let mut current_total: u64 = page_files.iter().map(|f| f.bytes).sum::<u64>() + runs_bytes;
    let mut evicted: u32 = 0;

    // Pass 1: Evict oldest UNPINNED per-page records across all files.
    while current_total > max_global_bytes {
        let mut best: Option<(usize, usize, &str, &str)> = None;
        for (fi, pf) in page_files.iter().enumerate() {
            if let Some((ri, rec)) = pf.records.iter().enumerate().find(|(_, r)| !r.pinned) {
                let replace = match best {
                    None => true,
                    Some((_, _, best_at, best_name)) => {
                        rec.at.as_str() < best_at
                            || (rec.at.as_str() == best_at && pf.name.as_str() < best_name)
                    }
                };
                if replace {
                    best = Some((fi, ri, rec.at.as_str(), pf.name.as_str()));
                }
            }
        }
        let Some((fi, ri, _, _)) = best else {
            break;
        };
        let pf = &mut page_files[fi];
        pf.records.remove(ri);
        let removed_line = pf.lines.remove(ri);
        let delta = removed_line.len() as u64 + 1;
        pf.bytes = pf.bytes.saturating_sub(delta);
        pf.dirty = true;
        current_total = current_total.saturating_sub(delta);
        evicted = evicted.saturating_add(1);
    }

    // Pass 2: Evict oldest run ledger entries.
    while current_total > max_global_bytes && !runs.is_empty() {
        runs.remove(0);
        let removed_line = run_lines.remove(0);
        let delta = removed_line.len() as u64 + 1;
        runs_bytes = runs_bytes.saturating_sub(delta);
        runs_dirty = true;
        current_total = current_total.saturating_sub(delta);
        evicted = evicted.saturating_add(1);
    }

    // Pass 3 (last resort): Evict oldest pinned per-page records.
    while current_total > max_global_bytes {
        let mut best: Option<(usize, &str, &str)> = None;
        for (fi, pf) in page_files.iter().enumerate() {
            if let Some(rec) = pf.records.first() {
                let replace = match best {
                    None => true,
                    Some((_, best_at, best_name)) => {
                        rec.at.as_str() < best_at
                            || (rec.at.as_str() == best_at && pf.name.as_str() < best_name)
                    }
                };
                if replace {
                    best = Some((fi, rec.at.as_str(), pf.name.as_str()));
                }
            }
        }
        let Some((fi, _, _)) = best else {
            break;
        };
        let pf = &mut page_files[fi];
        pf.records.remove(0);
        let removed_line = pf.lines.remove(0);
        let delta = removed_line.len() as u64 + 1;
        pf.bytes = pf.bytes.saturating_sub(delta);
        pf.dirty = true;
        current_total = current_total.saturating_sub(delta);
        evicted = evicted.saturating_add(1);
    }

    // Persist modified files atomically.
    for pf in page_files {
        if !pf.dirty {
            continue;
        }
        if pf.lines.is_empty() {
            let _ = atomic_remove(root, &pf.rel)?;
        } else {
            let mut out = String::with_capacity(pf.bytes as usize);
            for line in &pf.lines {
                out.push_str(line);
                out.push('\n');
            }
            atomic_write(root, &pf.rel, out.as_bytes())?;
        }
    }

    if runs_dirty {
        if run_lines.is_empty() {
            let _ = atomic_remove(root, &runs_rel)?;
        } else {
            let mut out = String::with_capacity(runs_bytes as usize);
            for line in &run_lines {
                out.push_str(line);
                out.push('\n');
            }
            atomic_write(root, &runs_rel, out.as_bytes())?;
        }
    }

    let final_bytes = total_history_bytes(root)?;
    let reclaimed = initial_bytes.saturating_sub(final_bytes);
    Ok((evicted, reclaimed))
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

pub(super) fn trim_records(
    mut entries: Vec<StoredHistoryRecord>,
    max_versions: usize,
    max_bytes: usize,
) -> (Vec<StoredHistoryRecord>, String) {
    while entries.len() > max_versions {
        if let Some(idx) = entries.iter().position(|e| !e.pinned) {
            entries.remove(idx);
        } else {
            entries.remove(0);
        }
    }
    let mut lines: Vec<String> = entries
        .iter()
        .filter_map(|e| serde_json::to_string(e).ok())
        .collect();
    let mut total_bytes: usize = lines.iter().map(|l| l.len() + 1).sum();
    while total_bytes > max_bytes && !lines.is_empty() {
        let idx = entries.iter().position(|e| !e.pinned).unwrap_or(0);
        let removed = lines.remove(idx);
        entries.remove(idx);
        total_bytes = total_bytes.saturating_sub(removed.len() + 1);
    }
    let mut out = String::with_capacity(total_bytes);
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    (entries, out)
}
