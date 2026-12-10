use super::*;

/// Reads all history entries for `logical_path` (oldest first).
pub fn read_history(
    root: &Path,
    logical_path: &str,
) -> Result<Vec<MemoryHistoryEntry>, MemoryError> {
    let rel = history_rel_path(logical_path);
    Ok(read_records_at(root, &rel)?
        .into_iter()
        .map(MemoryHistoryEntry::from)
        .collect())
}

/// Reads all stored history records keyed by `page_id` (oldest first).
pub fn read_history_records_by_page_id(
    root: &Path,
    page_id: &str,
) -> Result<Vec<StoredHistoryRecord>, MemoryError> {
    let rel = history_rel_path_for_page_id(page_id);
    read_records_at(root, &rel)
}

/// Reads all history entries keyed by `page_id` (oldest first), falling back to legacy
/// path-slug history if `page_id` differs from `path_to_slug(logical_path)` and the page-ID
/// file does not exist yet.
pub fn read_history_for_page(
    root: &Path,
    page_id: &str,
    logical_path: &str,
) -> Result<Vec<MemoryHistoryEntry>, MemoryError> {
    let primary = read_history_records_by_page_id(root, page_id)?;
    if !primary.is_empty() {
        return Ok(primary.into_iter().map(MemoryHistoryEntry::from).collect());
    }
    let fallback_slug = path_to_slug(logical_path);
    if fallback_slug != page_id {
        return read_history(root, logical_path);
    }
    Ok(Vec::new())
}

/// Looks up a specific revision's content for a page in `.history/<pageId>.jsonl` (with fallback
/// to legacy path-slug file if needed).
pub fn find_revision_content(
    root: &Path,
    page_id: &str,
    logical_path: &str,
    revision: &str,
) -> Result<Option<String>, MemoryError> {
    for rec in read_history_records_by_page_id(root, page_id)?
        .into_iter()
        .rev()
    {
        if rec.revision == revision {
            return Ok(Some(rec.content));
        }
    }
    let fallback_slug = path_to_slug(logical_path);
    if fallback_slug != page_id {
        for rec in read_records_at(root, &history_rel_path(logical_path))?
            .into_iter()
            .rev()
        {
            if rec.revision == revision {
                return Ok(Some(rec.content));
            }
        }
    }
    Ok(None)
}

pub(super) fn read_records_at(
    root: &Path,
    rel: &Path,
) -> Result<Vec<StoredHistoryRecord>, MemoryError> {
    let Some(raw) = safe_read_to_string(root, rel)? else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<StoredHistoryRecord>(trimmed) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// Appends one history entry keyed by `logical_path` and trims oldest-first to stay within
/// `max_versions`, `max_bytes`, and the global 16 MiB cap.
pub fn append_history(
    root: &Path,
    logical_path: &str,
    entry: MemoryHistoryEntry,
    max_versions: usize,
    max_bytes: usize,
) -> Result<(), MemoryError> {
    let page_id = path_to_slug(logical_path);
    append_history_for_page(
        root,
        &page_id,
        logical_path,
        entry,
        max_versions,
        max_bytes,
        AppendHistoryOptions::default(),
    )
}

/// Appends one history entry keyed by `page_id` with optional 5-minute external autosave
/// coalescing, pinned pre-image preservation, per-file limits, and 16 MiB global `.history/` cap.
pub fn append_history_for_page(
    root: &Path,
    page_id: &str,
    logical_path: &str,
    entry: MemoryHistoryEntry,
    max_versions: usize,
    max_bytes: usize,
    opts: AppendHistoryOptions,
) -> Result<(), MemoryError> {
    let rel = history_rel_path_for_page_id(page_id);
    let mut records = read_records_at(root, &rel)?;

    let mut new_rec = StoredHistoryRecord::from(entry);
    new_rec.pinned = opts.pinned;
    new_rec.autosave = opts.autosave;
    new_rec.window_start_at = opts.autosave.then(|| new_rec.at.clone());
    new_rec.path = Some(logical_path.to_owned());

    // 5-minute anchored external autosave coalescing: collapse consecutive unpinned autosaves
    // only while within `coalesce_window_secs` of the window's FIRST autosave (`window_start_at`).
    if opts.autosave
        && !opts.pinned
        && let Some(last) = records.last_mut()
        && last.autosave
        && !last.pinned
        && within_coalesce_window(
            last.window_start_at.as_deref().unwrap_or(&last.at),
            &new_rec.at,
            opts.coalesce_window_secs,
        )
    {
        let kept_prev = last.previous_revision.clone();
        let kept_window_start = last
            .window_start_at
            .clone()
            .or_else(|| Some(last.at.clone()));
        *last = new_rec;
        last.previous_revision = kept_prev;
        last.window_start_at = kept_window_start;
    } else {
        records.push(new_rec);
    }

    let (trimmed, serialized) = trim_records(records, max_versions, max_bytes);
    if trimmed.is_empty() {
        let _ = atomic_remove(root, &rel)?;
    } else {
        atomic_write(root, &rel, serialized.as_bytes())?;
    }

    if opts.global_max_bytes > 0 {
        let _ = enforce_global_history_cap(root, opts.global_max_bytes)?;
    }
    Ok(())
}

/// Pins the most recent history record matching `revision` (e.g. a dream or revert pre-image)
/// so routine trimming prefers evicting unpinned records first.
pub fn pin_history_revision(
    root: &Path,
    page_id: &str,
    revision: &str,
) -> Result<bool, MemoryError> {
    let rel = history_rel_path_for_page_id(page_id);
    let mut records = read_records_at(root, &rel)?;
    let mut changed = false;
    for rec in records.iter_mut().rev() {
        if rec.revision == revision {
            if !rec.pinned {
                rec.pinned = true;
                changed = true;
            }
            break;
        }
    }
    if changed {
        let serialized = serialize_records(&records);
        atomic_write(root, &rel, serialized.as_bytes())?;
    }
    Ok(changed)
}

pub(super) fn within_coalesce_window(prev_at: &str, next_at: &str, window_secs: u64) -> bool {
    if window_secs == 0 {
        return false;
    }
    let Ok(a) = DateTime::parse_from_rfc3339(prev_at) else {
        return false;
    };
    let Ok(b) = DateTime::parse_from_rfc3339(next_at) else {
        return false;
    };
    let delta = (b.timestamp() - a.timestamp()).unsigned_abs();
    delta <= window_secs
}
