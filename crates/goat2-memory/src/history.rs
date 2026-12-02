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

fn read_records_at(root: &Path, rel: &Path) -> Result<Vec<StoredHistoryRecord>, MemoryError> {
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

fn within_coalesce_window(prev_at: &str, next_at: &str, window_secs: u64) -> bool {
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

fn scrub_history_rel_file<F>(root: &Path, rel: &Path, predicate: &F) -> Result<u32, MemoryError>
where
    F: Fn(&MemoryHistoryEntry) -> bool,
{
    scrub_history_rel_records(root, rel, &|rec| {
        let as_entry = MemoryHistoryEntry::from(rec.clone());
        predicate(&as_entry)
    })
}

fn scrub_history_rel_records<F>(root: &Path, rel: &Path, predicate: &F) -> Result<u32, MemoryError>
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

// -----------------------------------------------------------------------------
// `.history/runs.jsonl` Day-Grouped Run Ledger
// -----------------------------------------------------------------------------

/// Reads all recorded runs from `.history/runs.jsonl` in chronological order (oldest first).
pub fn read_history_runs(root: &Path) -> Result<Vec<MemoryHistoryRun>, MemoryError> {
    let rel = runs_ledger_rel_path();
    let Some(raw) = safe_read_to_string(root, &rel)? else {
        return Ok(Vec::new());
    };
    let mut runs = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(run) = serde_json::from_str::<MemoryHistoryRun>(trimmed) {
            runs.push(run);
        }
    }
    Ok(runs)
}

/// Lists history runs newest-first, optionally filtered by `kind` and capped by `limit`.
pub fn list_history_runs(
    root: &Path,
    limit: Option<usize>,
    kind: Option<MemoryHistoryRunKind>,
) -> Result<Vec<MemoryHistoryRun>, MemoryError> {
    let mut runs = read_history_runs(root)?;
    if let Some(k) = kind {
        runs.retain(|r| r.kind == k);
    }
    runs.reverse();
    if let Some(lim) = limit {
        runs.truncate(lim);
    }
    Ok(runs)
}

/// Appends one run to `.history/runs.jsonl`.
///
/// `MemoryHistoryRunKind::Extraction` runs on the same UTC date (`YYYY-MM-DD`) and `device_id`
/// are day-grouped into a single daily extraction manifest rather than emitting one row per turn.
pub fn append_history_run(
    root: &Path,
    run: MemoryHistoryRun,
    global_max_bytes: u64,
) -> Result<MemoryHistoryRun, MemoryError> {
    let mut runs = read_history_runs(root)?;

    let recorded =
        if run.kind == MemoryHistoryRunKind::Extraction {
            let run_day = run.at.get(..10).unwrap_or("");
            if let Some(last) = runs.last_mut()
                && last.kind == MemoryHistoryRunKind::Extraction
                && last.device_id == run.device_id
                && last.reverted_by.is_none()
                && last.at.get(..10) == Some(run_day)
            {
                last.at = run.at.clone();
                for incoming_diff in run.files {
                    if let Some(existing) = last.files.iter_mut().find(|f| {
                        f.path == incoming_diff.path && f.page_id == incoming_diff.page_id
                    }) {
                        existing.after_revision = incoming_diff.after_revision;
                        if !incoming_diff.unified_diff.is_empty() {
                            if !existing.unified_diff.is_empty() {
                                existing.unified_diff.push('\n');
                            }
                            existing.unified_diff.push_str(&incoming_diff.unified_diff);
                        }
                        existing.facts_added = existing
                            .facts_added
                            .saturating_add(incoming_diff.facts_added);
                        existing.facts_moved_to_history = existing
                            .facts_moved_to_history
                            .saturating_add(incoming_diff.facts_moved_to_history);
                        existing.facts_removed = existing
                            .facts_removed
                            .saturating_add(incoming_diff.facts_removed);
                    } else {
                        last.files.push(incoming_diff);
                    }
                }
                let total_added: u32 = last.files.iter().map(|f| f.facts_added).sum();
                last.summary = format!(
                    "+{total_added} notes extracted across {} file(s) on {run_day}",
                    last.files.len()
                );
                last.clone()
            } else {
                runs.push(run.clone());
                run
            }
        } else {
            runs.push(run.clone());
            run
        };

    write_runs_ledger(root, &runs)?;
    if global_max_bytes > 0 {
        let _ = enforce_global_history_cap(root, global_max_bytes)?;
    }
    Ok(recorded)
}

/// Marks `target_run_id` as reverted by `revert_run_id` in `.history/runs.jsonl`.
pub fn mark_run_reverted(
    root: &Path,
    target_run_id: &str,
    revert_run_id: &str,
) -> Result<bool, MemoryError> {
    let mut runs = read_history_runs(root)?;
    let mut updated = false;
    for run in &mut runs {
        if run.run_id == target_run_id {
            run.reverted_by = Some(revert_run_id.to_owned());
            updated = true;
            break;
        }
    }
    if updated {
        write_runs_ledger(root, &runs)?;
    }
    Ok(updated)
}

/// Scrubs diffs and summaries matching `predicate` from `.history/runs.jsonl` (used by Permanent Forget).
/// Returns the number of scrubbed diff entries/runs.
pub fn scrub_runs_ledger<F, G>(
    root: &Path,
    file_diff_matches: F,
    summary_matches: G,
) -> Result<u32, MemoryError>
where
    F: Fn(&MemoryHistoryRun, &MemoryHistoryRunFileDiff) -> bool,
    G: Fn(&MemoryHistoryRun) -> bool,
{
    let rel = runs_ledger_rel_path();
    let Some(raw) = safe_read_to_string(root, &rel)? else {
        return Ok(0);
    };
    let mut kept_runs = Vec::new();
    let mut scrubbed: u32 = 0;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(mut run) = serde_json::from_str::<MemoryHistoryRun>(trimmed) else {
            scrubbed = scrubbed.saturating_add(1);
            continue;
        };
        let orig_files = run.files.len();
        let files = std::mem::take(&mut run.files);
        let mut kept_files = Vec::with_capacity(files.len());
        for diff in files {
            if file_diff_matches(&run, &diff) {
                scrubbed = scrubbed.saturating_add(1);
            } else {
                kept_files.push(diff);
            }
        }
        run.files = kept_files;
        let sum_hit = summary_matches(&run);
        if sum_hit {
            scrubbed = scrubbed.saturating_add(1);
            run.summary = "[redacted by permanent forget]".to_owned();
        }
        if orig_files > 0 && run.files.is_empty() {
            // All file diffs in this run were purged -> drop the run entry completely.
            continue;
        }
        if orig_files == 0 && sum_hit {
            continue;
        }
        kept_runs.push(run);
    }

    if scrubbed > 0 {
        if kept_runs.is_empty() {
            let _ = atomic_remove(root, &rel)?;
        } else {
            write_runs_ledger(root, &kept_runs)?;
        }
    }

    Ok(scrubbed)
}

fn write_runs_ledger(root: &Path, runs: &[MemoryHistoryRun]) -> Result<(), MemoryError> {
    let rel = runs_ledger_rel_path();
    let mut out = String::new();
    for run in runs {
        out.push_str(&serde_json::to_string(run)?);
        out.push('\n');
    }
    atomic_write(root, &rel, out.as_bytes())
}

// -----------------------------------------------------------------------------
// Unified Diff & Fact Delta Computation (hides `updated:` frontmatter churn)
// -----------------------------------------------------------------------------

/// Computes a concise unified diff (hiding `updated:` frontmatter timestamp churn) and structured
/// fact delta counters between `before` and `after`.
pub fn compute_unified_diff(path: &str, before: &str, after: &str) -> ComputedDiff {
    let old_lines = strip_updated_churn_lines(before);
    let new_lines = strip_updated_churn_lines(after);

    let ops = diff_lines(&old_lines, &new_lines);
    let mut diff_out = String::new();
    let mut added_current: Vec<String> = Vec::new();
    let mut removed_current: Vec<String> = Vec::new();
    let mut added_history: Vec<String> = Vec::new();

    let mut has_changes = false;
    for op in &ops {
        if !matches!(op, DiffOp::Equal(_)) {
            has_changes = true;
            break;
        }
    }

    if has_changes {
        diff_out.push_str(&format!("--- a/{path}\n+++ b/{path}\n"));
    }

    // Track section context while scanning ops.
    let mut in_history = false;
    for op in &ops {
        match op {
            DiffOp::Equal(line) => {
                if let Some(is_hist) = heading_sets_history(line) {
                    in_history = is_hist;
                }
            }
            DiffOp::Delete(line) => {
                if let Some(is_hist) = heading_sets_history(line) {
                    in_history = is_hist;
                }
                diff_out.push('-');
                diff_out.push_str(line);
                diff_out.push('\n');
                if !in_history && is_substantive_fact_line(line) {
                    removed_current.push(normalize_fact_line(line));
                }
            }
            DiffOp::Insert(line) => {
                if let Some(is_hist) = heading_sets_history(line) {
                    in_history = is_hist;
                }
                diff_out.push('+');
                diff_out.push_str(line);
                diff_out.push('\n');
                if is_substantive_fact_line(line) {
                    if in_history {
                        added_history.push(normalize_fact_line(line));
                    } else {
                        added_current.push(normalize_fact_line(line));
                    }
                }
            }
        }
    }

    // Estimate facts moved to History: either an added History line references a removed Current
    // line or carries `superseded:`.
    let removed_set: BTreeSet<&str> = removed_current.iter().map(String::as_str).collect();
    let mut facts_moved_to_history: u32 = 0;
    for h in &added_history {
        if h.contains("superseded:") || removed_set.iter().any(|r| !r.is_empty() && h.contains(r)) {
            facts_moved_to_history = facts_moved_to_history.saturating_add(1);
        }
    }
    let facts_added = added_current.len() as u32;
    let facts_removed = (removed_current.len() as u32).saturating_sub(facts_moved_to_history);

    // Cap stored diff size so run ledger stays compact.
    const MAX_DIFF_CHARS: usize = 8_192;
    if diff_out.chars().count() > MAX_DIFF_CHARS {
        let mut clipped: String = diff_out.chars().take(MAX_DIFF_CHARS).collect();
        clipped.push_str("\n... [diff truncated]\n");
        diff_out = clipped;
    }

    ComputedDiff {
        unified_diff: diff_out,
        facts_added,
        facts_moved_to_history,
        facts_removed,
    }
}

fn strip_updated_churn_lines(content: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut in_frontmatter = false;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if idx == 0 && trimmed == "---" {
            in_frontmatter = true;
            out.push(line);
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" || trimmed == "..." {
                in_frontmatter = false;
                out.push(line);
                continue;
            }
            if trimmed.to_ascii_lowercase().starts_with("updated:") {
                continue;
            }
        }
        out.push(line);
    }
    out
}

fn heading_sets_history(line: &str) -> Option<bool> {
    let trimmed = line.trim();
    if let Some(rest) = trimmed
        .strip_prefix("## ")
        .or_else(|| trimmed.strip_prefix("### "))
    {
        let lower = rest.trim().to_ascii_lowercase();
        let is_hist =
            lower == "history" || lower.starts_with("history ") || lower.starts_with("history:");
        return Some(is_hist);
    }
    None
}

fn is_substantive_fact_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t == "---" || t.starts_with('#') {
        return false;
    }
    if t.starts_with("<!--") && t.ends_with("-->") {
        return t.contains("superseded:");
    }
    true
}

fn normalize_fact_line(line: &str) -> String {
    line.trim()
        .trim_start_matches('-')
        .trim_start_matches('*')
        .trim()
        .to_lowercase()
}

// -----------------------------------------------------------------------------
// 3-Way Reverse Merge (Non-Destructive 1-Click Revert)
// -----------------------------------------------------------------------------

/// Performs a line-level 3-way reverse merge to undo run `R` (`before_run` -> `after_run`)
/// against `current` while preserving later manual edits made after run `R`.
///
/// Algebraically, this is a 3-way merge with:
/// - `base`   = `after_run`
/// - `ours`   = `current` (post-run state including later user edits)
/// - `theirs` = `before_run` (pre-run state we want to revert toward)
pub fn three_way_reverse_merge(
    before_run: &str,
    after_run: &str,
    current: &str,
) -> ReverseMergeOutcome {
    if current == after_run {
        return ReverseMergeOutcome {
            merged: before_run.to_owned(),
            had_later_edits: false,
            had_conflicts: false,
        };
    }

    let base_lines: Vec<&str> = split_lines_keep_trailing(after_run);
    let ours_lines: Vec<&str> = split_lines_keep_trailing(current);
    let theirs_lines: Vec<&str> = split_lines_keep_trailing(before_run);

    let ours_hunks = compute_hunks(&base_lines, &ours_lines);
    let theirs_hunks = compute_hunks(&base_lines, &theirs_lines);

    let mut merged_lines: Vec<&str> = Vec::with_capacity(ours_lines.len().max(theirs_lines.len()));
    let mut had_conflicts = false;

    let mut base_pos: usize = 0;
    let mut oi: usize = 0;
    let mut ti: usize = 0;

    while oi < ours_hunks.len() || ti < theirs_hunks.len() {
        let next_o = ours_hunks.get(oi);
        let next_t = theirs_hunks.get(ti);

        match (next_o, next_t) {
            (Some(oh), Some(th)) => {
                // Non-overlapping: ours strictly before theirs
                if oh.base_end < th.base_start
                    || (oh.base_end == th.base_start && oh.base_start < th.base_start)
                {
                    merged_lines.extend_from_slice(&base_lines[base_pos..oh.base_start]);
                    merged_lines.extend_from_slice(&ours_lines[oh.new_start..oh.new_end]);
                    base_pos = oh.base_end;
                    oi += 1;
                } else if th.base_end < oh.base_start
                    || (th.base_end == oh.base_start && th.base_start < oh.base_start)
                {
                    // Non-overlapping: theirs strictly before ours
                    merged_lines.extend_from_slice(&base_lines[base_pos..th.base_start]);
                    merged_lines.extend_from_slice(&theirs_lines[th.new_start..th.new_end]);
                    base_pos = th.base_end;
                    ti += 1;
                } else {
                    // Overlapping region: group all mutually overlapping hunks together.
                    let region_start = oh.base_start.min(th.base_start);
                    let mut region_end = oh.base_end.max(th.base_end);
                    let o_start_idx = oi;
                    let t_start_idx = ti;
                    oi += 1;
                    ti += 1;

                    loop {
                        let mut grew = false;
                        while let Some(h) = ours_hunks.get(oi) {
                            if h.base_start <= region_end {
                                region_end = region_end.max(h.base_end);
                                oi += 1;
                                grew = true;
                            } else {
                                break;
                            }
                        }
                        while let Some(h) = theirs_hunks.get(ti) {
                            if h.base_start <= region_end {
                                region_end = region_end.max(h.base_end);
                                ti += 1;
                                grew = true;
                            } else {
                                break;
                            }
                        }
                        if !grew {
                            break;
                        }
                    }

                    merged_lines.extend_from_slice(&base_lines[base_pos..region_start]);

                    // Reconstruct ours and theirs slices over [region_start..region_end].
                    let ours_slice = reconstruct_region(
                        &base_lines,
                        &ours_lines,
                        &ours_hunks[o_start_idx..oi],
                        region_start,
                        region_end,
                    );
                    let theirs_slice = reconstruct_region(
                        &base_lines,
                        &theirs_lines,
                        &theirs_hunks[t_start_idx..ti],
                        region_start,
                        region_end,
                    );

                    if ours_slice == theirs_slice {
                        merged_lines.extend(ours_slice);
                    } else {
                        // True overlapping conflict: non-destructively preserve later manual edits (`ours`)
                        // while also retaining any pre-run lines from `theirs` that were neither in `base`
                        // nor already in `ours` (e.g. a concurrent append at EOF!).
                        let base_region = &base_lines[region_start..region_end];
                        let pure_append_both = base_region.is_empty();
                        if pure_append_both {
                            merged_lines.extend(theirs_slice.iter().copied());
                            for line in &ours_slice {
                                if !theirs_slice.contains(line) {
                                    merged_lines.push(*line);
                                }
                            }
                        } else {
                            // True overlapping conflict on the same lines: preserve later manual
                            // edits (`ours`) cleanly without duplicating both versions inline, and
                            // signal `had_conflicts = true` so the caller can materialize the
                            // displaced pre-run version under `conflicts/`.
                            had_conflicts = true;
                            merged_lines.extend(ours_slice);
                        }
                    }
                    base_pos = region_end;
                }
            }
            (Some(oh), None) => {
                merged_lines.extend_from_slice(&base_lines[base_pos..oh.base_start]);
                merged_lines.extend_from_slice(&ours_lines[oh.new_start..oh.new_end]);
                base_pos = oh.base_end;
                oi += 1;
            }
            (None, Some(th)) => {
                merged_lines.extend_from_slice(&base_lines[base_pos..th.base_start]);
                merged_lines.extend_from_slice(&theirs_lines[th.new_start..th.new_end]);
                base_pos = th.base_end;
                ti += 1;
            }
            (None, None) => break,
        }
    }

    if base_pos < base_lines.len() {
        merged_lines.extend_from_slice(&base_lines[base_pos..]);
    }

    let mut merged = merged_lines.join("\n");
    let want_trailing_nl =
        before_run.ends_with('\n') || current.ends_with('\n') || after_run.ends_with('\n');
    if !merged.is_empty() && want_trailing_nl && !merged.ends_with('\n') {
        merged.push('\n');
    }

    ReverseMergeOutcome {
        merged,
        had_later_edits: true,
        had_conflicts,
    }
}

fn split_lines_keep_trailing(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    s.lines().collect()
}

#[derive(Debug, Clone, Copy)]
struct DiffHunk {
    base_start: usize,
    base_end: usize,
    new_start: usize,
    new_end: usize,
}

fn reconstruct_region<'a>(
    base: &[&'a str],
    new_lines: &[&'a str],
    hunks: &[DiffHunk],
    region_start: usize,
    region_end: usize,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut pos = region_start;
    for h in hunks {
        if h.base_start > pos {
            out.extend_from_slice(&base[pos..h.base_start]);
        }
        out.extend_from_slice(&new_lines[h.new_start..h.new_end]);
        pos = h.base_end;
    }
    if pos < region_end {
        out.extend_from_slice(&base[pos..region_end]);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp<'a> {
    Equal(&'a str),
    Delete(&'a str),
    Insert(&'a str),
}

fn compute_hunks(base: &[&str], new_lines: &[&str]) -> Vec<DiffHunk> {
    let ops = diff_lines(base, new_lines);
    let mut hunks = Vec::new();
    let mut bi = 0usize;
    let mut ni = 0usize;
    let mut cur: Option<DiffHunk> = None;

    for op in ops {
        match op {
            DiffOp::Equal(_) => {
                if let Some(h) = cur.take() {
                    hunks.push(h);
                }
                bi += 1;
                ni += 1;
            }
            DiffOp::Delete(_) => {
                match &mut cur {
                    Some(h) => h.base_end = bi + 1,
                    None => {
                        cur = Some(DiffHunk {
                            base_start: bi,
                            base_end: bi + 1,
                            new_start: ni,
                            new_end: ni,
                        });
                    }
                }
                bi += 1;
            }
            DiffOp::Insert(_) => {
                match &mut cur {
                    Some(h) => h.new_end = ni + 1,
                    None => {
                        cur = Some(DiffHunk {
                            base_start: bi,
                            base_end: bi,
                            new_start: ni,
                            new_end: ni + 1,
                        });
                    }
                }
                ni += 1;
            }
        }
    }
    if let Some(h) = cur {
        hunks.push(h);
    }
    hunks
}

/// Pure-Rust line LCS diff with common prefix/suffix stripping and safe size fallback.
fn diff_lines<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<DiffOp<'a>> {
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < (old.len() - prefix)
        && suffix < (new.len() - prefix)
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mid_old = &old[prefix..old.len() - suffix];
    let mid_new = &new[prefix..new.len() - suffix];

    let mut ops = Vec::with_capacity(old.len() + new.len());
    for &line in &old[..prefix] {
        ops.push(DiffOp::Equal(line));
    }

    // Bound DP matrix cells to avoid quadratic blowup on huge 64 KiB synthetic files.
    const MAX_DP_CELLS: usize = 512 * 512;
    let m = mid_old.len();
    let n = mid_new.len();

    if m == 0 {
        for &line in mid_new {
            ops.push(DiffOp::Insert(line));
        }
    } else if n == 0 {
        for &line in mid_old {
            ops.push(DiffOp::Delete(line));
        }
    } else if m.saturating_mul(n) > MAX_DP_CELLS {
        for &line in mid_old {
            ops.push(DiffOp::Delete(line));
        }
        for &line in mid_new {
            ops.push(DiffOp::Insert(line));
        }
    } else {
        let cols = n + 1;
        let mut dp = vec![0u32; (m + 1) * cols];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * cols + j] = if mid_old[i] == mid_new[j] {
                    dp[(i + 1) * cols + (j + 1)] + 1
                } else {
                    dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                };
            }
        }
        let mut i = 0;
        let mut j = 0;
        while i < m && j < n {
            if mid_old[i] == mid_new[j] {
                ops.push(DiffOp::Equal(mid_old[i]));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(DiffOp::Delete(mid_old[i]));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(mid_new[j]));
                j += 1;
            }
        }
        while i < m {
            ops.push(DiffOp::Delete(mid_old[i]));
            i += 1;
        }
        while j < n {
            ops.push(DiffOp::Insert(mid_new[j]));
            j += 1;
        }
    }

    for &line in &old[old.len() - suffix..] {
        ops.push(DiffOp::Equal(line));
    }

    ops
}

fn trim_records(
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

fn serialize_records(entries: &[StoredHistoryRecord]) -> String {
    let mut out = String::new();
    for entry in entries {
        if let Ok(line) = serde_json::to_string(entry) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}
