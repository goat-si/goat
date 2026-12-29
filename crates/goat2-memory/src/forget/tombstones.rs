use super::*;

/// Reads all tombstones from `forgotten.jsonl`.
pub fn read_tombstones(root: &Path) -> Result<Vec<ForgetTombstone>, MemoryError> {
    let Some(raw) = safe_read_to_string(root, Path::new(FORGOTTEN_PATH))? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(ts) = serde_json::from_str::<ForgetTombstone>(trimmed) {
            out.push(ts);
        }
    }
    Ok(out)
}

/// Reads raw non-empty lines of `forgotten.jsonl` for snapshot serialization.
pub fn read_forgotten_lines(root: &Path) -> Result<Vec<String>, MemoryError> {
    let Some(raw) = safe_read_to_string(root, Path::new(FORGOTTEN_PATH))? else {
        return Ok(Vec::new());
    };
    Ok(raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Migrates any legacy v1 plaintext `sentence` tombstones in `forgotten.jsonl` to salted
/// shingle hashes + redacted labels in place, returning the number of migrated entries.
pub fn migrate_legacy_plaintext_tombstones(root: &Path) -> Result<u32, MemoryError> {
    let existing = read_tombstones(root)?;
    let mut migrated: u32 = 0;
    let mut updated = Vec::with_capacity(existing.len());
    for ts in existing {
        if ts.sentence.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            let safe = ts.redacted_for_disk();
            if safe.sentence.is_none() {
                migrated = migrated.saturating_add(1);
            }
            updated.push(safe);
        } else {
            updated.push(ts);
        }
    }
    if migrated > 0 {
        write_tombstones(root, &updated)?;
    }
    Ok(migrated)
}

/// Appends `tombstone` (redacted to salted shingle hashes — zero plaintext sentence) to
/// `forgotten.jsonl` if no identical `tombstone_id` already exists. Returns `true` if newly appended.
pub fn append_tombstone(root: &Path, tombstone: &ForgetTombstone) -> Result<bool, MemoryError> {
    let mut existing = read_tombstones(root)?;
    if existing
        .iter()
        .any(|t| t.tombstone_id == tombstone.tombstone_id)
    {
        return Ok(false);
    }
    existing.push(tombstone.redacted_for_disk());
    write_tombstones(root, &existing)?;
    Ok(true)
}

/// Records that `device_id` has completed local purge for `tombstone_id`.
pub fn record_device_purge_ack(
    root: &Path,
    tombstone_id: &str,
    device_id: &str,
) -> Result<bool, MemoryError> {
    let mut existing = read_tombstones(root)?;
    let mut changed = false;
    for ts in &mut existing {
        if ts.tombstone_id == tombstone_id {
            if ts.purged_devices.insert(device_id.to_owned()) {
                changed = true;
            }
            break;
        }
    }
    if changed {
        write_tombstones(root, &existing)?;
    }
    Ok(changed)
}

/// Merges raw tombstone lines (from a snapshot) into `forgotten.jsonl` deduplicating by `tombstone_id`.
pub fn merge_forgotten_lines(
    root: &Path,
    lines: &[String],
) -> Result<Vec<ForgetTombstone>, MemoryError> {
    let mut existing = read_tombstones(root)?;
    let mut seen: BTreeSet<String> = existing.iter().map(|t| t.tombstone_id.clone()).collect();
    let mut newly_added = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(ts) = serde_json::from_str::<ForgetTombstone>(trimmed) {
            let safe_ts = ts.redacted_for_disk();
            if seen.insert(safe_ts.tombstone_id.clone()) {
                existing.push(safe_ts.clone());
                newly_added.push(safe_ts);
            }
        }
    }
    if !newly_added.is_empty() {
        write_tombstones(root, &existing)?;
    }
    Ok(newly_added)
}

pub(super) fn write_tombstones(
    root: &Path,
    tombstones: &[ForgetTombstone],
) -> Result<(), MemoryError> {
    let mut out = String::new();
    for ts in tombstones {
        out.push_str(&serde_json::to_string(ts)?);
        out.push('\n');
    }
    atomic_write(root, Path::new(FORGOTTEN_PATH), out.as_bytes())
}

/// Checks anti-resurrection against all tombstones for a candidate write/remember.
pub fn check_anti_resurrection<'a>(
    tombstones: &'a [ForgetTombstone],
    path: Option<&str>,
    memory_id: Option<&str>,
    source_id: Option<&str>,
    text: &str,
) -> Option<&'a ForgetTombstone> {
    let candidate = Candidate::new(text);
    tombstones
        .iter()
        .find(|ts| ts.matches_candidate(path, memory_id, source_id, &candidate))
}

/// Returns `true` if a remote Put or snapshot file on `logical_path` with `(hlc, origin)` is
/// strictly older than an existing whole-path forget tombstone for that path.
pub fn is_superseded_by_whole_path_tombstone(
    tombstones: &[ForgetTombstone],
    logical_path: &str,
    hlc: &MemoryHlc,
    origin: &str,
) -> bool {
    tombstones.iter().any(|ts| {
        ts.is_whole_path_tombstone()
            && ts.path.as_deref() == Some(logical_path)
            && ts
                .hlc
                .as_ref()
                .zip(ts.origin.as_deref())
                .is_some_and(|(f_hlc, f_origin)| {
                    crate::hlc::compare_hlc_origin(hlc, origin, f_hlc, f_origin)
                        == std::cmp::Ordering::Less
                })
    })
}

/// Scrubs content against ALL tombstones in `forgotten.jsonl`.
/// Returns `None` if the entire path is tombstoned or if scrubbing empties the file.
pub fn scrub_content_against_tombstones(
    tombstones: &[ForgetTombstone],
    logical_path: &str,
    content: &str,
) -> Option<String> {
    let mut cur = content.to_owned();
    for ts in tombstones {
        if let Some(tp) = &ts.path {
            if ts.is_whole_path_tombstone() {
                if (logical_path == tp
                    || conflict_target_slug(logical_path) == Some(path_to_slug(tp).as_str()))
                    && let Some(ref forgotten_sha) = ts.content_sha256
                    && sha256_hex(cur.as_bytes()) == *forgotten_sha
                {
                    return None;
                }
                continue;
            }
            if !crate::parts::same_page_family(logical_path, tp)
                && conflict_target_slug(logical_path) != Some(path_to_slug(tp).as_str())
            {
                continue;
            }
        }
        let (next, _) = scrub_markdown_for_tombstone(&cur, ts);
        cur = next;
        if !has_substantive_markdown_content(&cur) {
            return None;
        }
    }
    Some(cur)
}
