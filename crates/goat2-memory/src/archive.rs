//! Device-local `.archive/<path>` storage for rotated and pruned `## History` entries.
//!
//! Active memory pages keep their newest [`MEMORY_ACTIVE_HISTORY_MAX_ENTRIES`] (10) non-pinned
//! `## History` entries (plus any pinned `## History` entries). Older or trimmed entries are
//! offloaded idempotently to `<memory_root>/.archive/<logical_path>`, which is dot-prefixed so
//! listing, FTS/vector recall, storage budgets, watcher self-echo, and Pen 2 sync ignore it.
//!
//! Writes serialize under `MemoryStore`, re-check live `forgotten.jsonl` tombstones and secrets
//! fail-closed, and refuse with [`MemoryError::FileTooLarge`] instead of silently dropping entries
//! when an archive file would exceed [`ARCHIVE_FILE_MAX_BYTES`]. Permanent `forget` (local, remote
//! incremental, and snapshot) scrubs `.archive/` under the same thread/bot scope rules.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::MemoryError;
use crate::forget::{BotPurgeScope, ForgetTombstone, ThreadPurgeScope};
use crate::io::{atomic_remove, atomic_write, safe_read_to_string};
use crate::paths::{ARCHIVE_DIR, classify_path, resolve_no_symlinks};
use crate::secrets::scan_for_secrets;

/// Maximum non-pinned `## History` entries kept on an active memory page (Aside parity).
pub const MEMORY_ACTIVE_HISTORY_MAX_ENTRIES: usize = 10;

/// Fail-closed per-file byte ceiling for a single `.archive/<path>` file (2 MiB).
/// When an append would exceed this ceiling, [`append_entries_to_archive`] returns
/// [`MemoryError::FileTooLarge`] rather than silently evicting entries.
pub const ARCHIVE_FILE_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Computes the validated relative path `.archive/<logical_path>` for an allowed memory page.
pub fn archive_rel_path(logical_path: &str) -> Result<PathBuf, MemoryError> {
    let info = classify_path(logical_path)?;
    Ok(PathBuf::from(ARCHIVE_DIR).join(&info.path))
}

fn is_h2(trimmed: &str) -> bool {
    trimmed.starts_with("## ") && !trimmed.starts_with("###")
}

fn is_bullet_line(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("- ") || t.starts_with("* ")
}

/// Returns `true` if a `## History` entry carries any explicit pin marker (`<!-- dream:pin -->`,
/// `pinned`, `core:true`, `provenance:core`, `[pinned]`, `[core]`, `pinned:`, `core preference`).
pub fn is_pinned_history_entry(entry: &[String]) -> bool {
    for line in entry {
        let lower = line.to_ascii_lowercase();
        if lower.contains("dream:pin")
            || lower.contains("core:true")
            || lower.contains("provenance:core")
            || lower.contains("[pinned]")
            || lower.contains("[core]")
            || lower.contains("pinned:")
            || lower.contains("core preference")
        {
            return true;
        }
        let mut cursor = lower.as_str();
        while let Some(start) = cursor.find("<!--") {
            let rest = &cursor[start + 4..];
            let (body, next) = match rest.find("-->") {
                Some(end) => (&rest[..end], &rest[end + 3..]),
                None => (rest, ""),
            };
            if body.contains("pinned") || body.contains("dream:pin") {
                return true;
            }
            cursor = next;
        }
    }
    false
}

/// Groups non-empty lines inside a `## History` section into logical entries:
/// a `<!-- ... -->` comment starts an entry (attaching its immediately following bullet/lines),
/// a bullet not immediately following a comment starts an entry, and any other line continues the
/// open entry.
pub fn group_history_entries(lines: &[String]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut after_comment = false;
    for line in lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let is_comment = t.starts_with("<!--") && t.ends_with("-->");
        let starts = is_comment || (is_bullet_line(line) && !after_comment) || out.is_empty();
        if starts {
            out.push(vec![line.clone()]);
        } else if let Some(last) = out.last_mut() {
            last.push(line.clone());
        }
        after_comment = is_comment;
    }
    out
}

/// Canonical deduplication key for a history entry (trimmed lines joined by `\n`).
pub fn history_entry_key(entry: &[String]) -> String {
    entry
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Finds the line range `(heading_idx, section_end_idx)` of the `## History` section in `lines`.
fn find_history_section_range(lines: &[String]) -> Option<(usize, usize)> {
    let mut in_frontmatter = false;
    let mut heading_idx = None;
    for (idx, line) in lines.iter().enumerate() {
        let t = line.trim();
        if idx == 0 && t == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if t == "---" || t == "..." {
                in_frontmatter = false;
            }
            continue;
        }
        if is_h2(t) {
            if heading_idx.is_some() {
                return heading_idx.map(|h| (h, idx));
            }
            if t == "## History" {
                heading_idx = Some(idx);
            }
        }
    }
    heading_idx.map(|h| (h, lines.len()))
}

/// Extracts all logical entries from the `## History` section of `content`.
pub fn parse_history_section_entries(content: &str) -> Vec<Vec<String>> {
    let lines: Vec<String> = content.lines().map(str::to_owned).collect();
    let Some((heading, end)) = find_history_section_range(&lines) else {
        return Vec::new();
    };
    group_history_entries(&lines[heading + 1..end])
}

/// Splits an active page's `## History` section so it retains:
/// - ALL pinned `## History` entries, AND
/// - the newest `max_active_entries` non-pinned entries (chronologically newest = tail of section).
///
/// Returns `(updated_active_content, overflow_entries_oldest_first)`. When no non-pinned entries
/// overflow, returns `(content.to_owned(), Vec::new())` without modifying formatting.
pub fn split_history_for_archival(
    content: &str,
    max_active_entries: usize,
) -> (String, Vec<Vec<String>>) {
    let lines: Vec<String> = content.lines().map(str::to_owned).collect();
    let Some((heading, end)) = find_history_section_range(&lines) else {
        return (content.to_owned(), Vec::new());
    };
    let entries = group_history_entries(&lines[heading + 1..end]);
    let non_pinned_indices: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| (!is_pinned_history_entry(e)).then_some(i))
        .collect();
    if non_pinned_indices.len() <= max_active_entries {
        return (content.to_owned(), Vec::new());
    }
    let overflow_count = non_pinned_indices.len() - max_active_entries;
    let overflow_idx_set: BTreeSet<usize> = non_pinned_indices
        .into_iter()
        .take(overflow_count)
        .collect();

    let mut overflow = Vec::with_capacity(overflow_count);
    let mut kept_lines: Vec<String> = Vec::new();
    for (idx, entry) in entries.into_iter().enumerate() {
        if overflow_idx_set.contains(&idx) {
            overflow.push(entry);
        } else {
            kept_lines.extend(entry);
        }
    }

    let mut rebuilt: Vec<String> = Vec::with_capacity(lines.len());
    rebuilt.extend_from_slice(&lines[..=heading]);
    rebuilt.extend(kept_lines);
    if end < lines.len() {
        rebuilt.push(String::new());
        rebuilt.extend_from_slice(&lines[end..]);
    }
    let mut out = rebuilt.join("\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    (out, overflow)
}

/// Collects any non-tombstoned `## History` entries that existed in `before` and are no longer
/// present in `after` (deduplicated, preserving original order) so they can be archived to
/// `.archive/<path>` before the live edit commits.
pub fn extract_removed_history_entries(
    before: &str,
    after: &str,
    tombstones: &[ForgetTombstone],
    logical_path: &str,
) -> Vec<Vec<String>> {
    let before_entries = parse_history_section_entries(before);
    if before_entries.is_empty() {
        return Vec::new();
    }
    let after_keys: BTreeSet<String> = parse_history_section_entries(after)
        .iter()
        .map(|e| history_entry_key(e))
        .filter(|k| !k.is_empty())
        .collect();

    let mut removed = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in before_entries {
        let key = history_entry_key(&entry);
        if key.is_empty() || after_keys.contains(&key) || !seen.insert(key) {
            continue;
        }
        let joined = entry.join("\n");
        let tombstoned = tombstones.iter().any(|t| {
            t.matches_item(Some(logical_path), None, None, &joined)
                || entry
                    .iter()
                    .any(|line| t.matches_item(Some(logical_path), None, None, line.trim()))
        });
        if !tombstoned {
            removed.push(entry);
        }
    }
    removed
}

fn entry_matches_tombstones(
    entry: &[String],
    logical_path: &str,
    tombstones: &[ForgetTombstone],
) -> bool {
    let joined = entry.join("\n");
    tombstones.iter().any(|t| {
        t.matches_item(Some(logical_path), None, None, &joined)
            || entry
                .iter()
                .any(|line| t.matches_item(Some(logical_path), None, None, line.trim()))
    })
}

fn render_archive_file(logical_path: &str, entries: &[Vec<String>]) -> String {
    let mut out = format!(
        "# Archived memory: {logical_path}\n\n\
         Older History moved out of the page. Device-local: not synced or recalled.\n\n\
         ## History\n\n"
    );
    for (idx, entry) in entries.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        for line in entry {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Appends `entries` idempotently to `<root>/.archive/<logical_path>` with a fail-closed cap check.
///
/// - Filters out entries matching any live `tombstones` or `scan_for_secrets`.
/// - Deduplicates against entries already in `.archive/<logical_path>` (safe to replay on recovery).
/// - Returns [`MemoryError::FileTooLarge`] without writing if the resulting archive would exceed
///   [`ARCHIVE_FILE_MAX_BYTES`] (never silently drops entries).
/// - Returns the number of newly appended entries.
pub fn append_entries_to_archive(
    root: &Path,
    logical_path: &str,
    entries: &[Vec<String>],
    tombstones: &[ForgetTombstone],
) -> Result<usize, MemoryError> {
    append_entries_to_archive_with_cap(
        root,
        logical_path,
        entries,
        tombstones,
        ARCHIVE_FILE_MAX_BYTES,
    )
}

/// Same as [`append_entries_to_archive`] with an explicit byte ceiling (used by tests).
pub fn append_entries_to_archive_with_cap(
    root: &Path,
    logical_path: &str,
    entries: &[Vec<String>],
    tombstones: &[ForgetTombstone],
    max_bytes: usize,
) -> Result<usize, MemoryError> {
    if entries.is_empty() {
        return Ok(0);
    }
    let rel = archive_rel_path(logical_path)?;
    let existing_raw = safe_read_to_string(root, &rel)?.unwrap_or_default();
    let mut combined = parse_history_section_entries(&existing_raw);
    let mut seen: BTreeSet<String> = combined
        .iter()
        .map(|e| history_entry_key(e))
        .filter(|k| !k.is_empty())
        .collect();

    let mut added = 0usize;
    for entry in entries {
        let key = history_entry_key(entry);
        if key.is_empty() || seen.contains(&key) {
            continue;
        }
        let joined = entry.join("\n");
        if scan_for_secrets(&joined).is_err() {
            continue;
        }
        if entry_matches_tombstones(entry, logical_path, tombstones) {
            continue;
        }
        seen.insert(key);
        combined.push(entry.clone());
        added += 1;
    }
    if added == 0 {
        return Ok(0);
    }

    let rendered = render_archive_file(logical_path, &combined);
    if rendered.len() > max_bytes {
        return Err(MemoryError::FileTooLarge {
            path: rel.to_string_lossy().into_owned(),
            bytes: rendered.len() as u64,
            max_bytes: max_bytes as u64,
        });
    }
    atomic_write(root, &rel, rendered.as_bytes())?;
    Ok(added)
}

/// Recursively scrubs `<root>/.archive/**` against `tombstone`, honoring `thread_scope` and
/// `bot_scope` (identical visibility boundaries to [`crate::forget::purge_files_and_history_with_bot_scope`]).
/// Returns the number of scrubbed entries/files.
pub fn scrub_archive_for_tombstone(
    root: &Path,
    tombstone: &ForgetTombstone,
    thread_scope: ThreadPurgeScope<'_>,
    bot_scope: BotPurgeScope<'_>,
) -> Result<u32, MemoryError> {
    let archive_root = resolve_no_symlinks(root, Path::new(ARCHIVE_DIR))?;
    if !archive_root.is_dir() {
        return Ok(0);
    }
    let mut archive_files = Vec::new();
    collect_archive_files_recursive(&archive_root, "", &mut archive_files)?;
    archive_files.sort();

    let allowed_thread_file = match thread_scope {
        ThreadPurgeScope::OnlyThread(tid) => Some(format!("threads/{tid}.md")),
        _ => None,
    };

    let mut scrubbed: u32 = 0;
    for logical_path in archive_files {
        if logical_path.starts_with("threads/") {
            match thread_scope {
                ThreadPurgeScope::None => continue,
                ThreadPurgeScope::OnlyThread(_)
                    if allowed_thread_file.as_deref() != Some(logical_path.as_str()) =>
                {
                    continue;
                }
                _ => {}
            }
        }
        if let Some(rest) = logical_path.strip_prefix("bots/") {
            let bot_id = rest.split('/').next().unwrap_or("");
            match bot_scope {
                BotPurgeScope::None => continue,
                BotPurgeScope::OnlyBot(allowed) if bot_id != allowed => continue,
                BotPurgeScope::All | BotPurgeScope::OnlyBot(_) => {}
            }
        }

        let rel = PathBuf::from(ARCHIVE_DIR).join(&logical_path);
        if tombstone.is_whole_path_tombstone() {
            if let Some(tp) = tombstone.path.as_deref()
                && (logical_path == tp || crate::parts::same_page_family(&logical_path, tp))
                && atomic_remove(root, &rel)?
            {
                scrubbed = scrubbed.saturating_add(1);
            }
            continue;
        }
        if let Some(tp) = tombstone.path.as_deref()
            && !crate::parts::same_page_family(&logical_path, tp)
        {
            continue;
        }

        let Some(raw) = safe_read_to_string(root, &rel)? else {
            continue;
        };
        let entries = parse_history_section_entries(&raw);
        let mut kept = Vec::with_capacity(entries.len());
        let mut removed_here: u32 = 0;
        for entry in entries {
            if entry_matches_tombstones(&entry, &logical_path, std::slice::from_ref(tombstone)) {
                removed_here = removed_here.saturating_add(1);
            } else {
                kept.push(entry);
            }
        }
        if removed_here == 0 {
            continue;
        }
        scrubbed = scrubbed.saturating_add(removed_here);
        if kept.is_empty() {
            let _ = atomic_remove(root, &rel)?;
        } else {
            let rendered = render_archive_file(&logical_path, &kept);
            atomic_write(root, &rel, rendered.as_bytes())?;
        }
    }
    Ok(scrubbed)
}

fn collect_archive_files_recursive(
    dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<String>,
) -> Result<(), MemoryError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let rel = if rel_prefix.is_empty() {
            name
        } else {
            format!("{rel_prefix}/{name}")
        };
        if meta.is_dir() {
            collect_archive_files_recursive(&entry.path(), &rel, out)?;
        } else if meta.is_file() && rel.ends_with(".md") {
            out.push(rel);
        }
    }
    Ok(())
}

fn path_allowed_by_scopes(
    logical_path: &str,
    thread_scope: ThreadPurgeScope<'_>,
    bot_scope: BotPurgeScope<'_>,
) -> bool {
    if logical_path.starts_with("threads/") {
        match thread_scope {
            ThreadPurgeScope::None => return false,
            ThreadPurgeScope::OnlyThread(tid) if logical_path != format!("threads/{tid}.md") => {
                return false;
            }
            _ => {}
        }
    }
    if let Some(rest) = logical_path.strip_prefix("bots/") {
        let bot_id = rest.split('/').next().unwrap_or("");
        match bot_scope {
            BotPurgeScope::None => return false,
            BotPurgeScope::OnlyBot(allowed) if bot_id != allowed => return false,
            _ => {}
        }
    }
    true
}

fn tombstone_matches_logical_and_text(
    tombstone: &ForgetTombstone,
    logical_path: &str,
    text: &str,
) -> bool {
    if tombstone.is_whole_path_tombstone() {
        return tombstone.path.as_deref() == Some(logical_path);
    }
    if let Some(ref tp) = tombstone.path
        && !crate::parts::same_page_family(logical_path, tp)
    {
        return false;
    }
    text.lines()
        .any(|line| tombstone.matches_item(None, None, None, line))
        || tombstone.matches_item(None, None, None, text)
}

/// Scrubs `.dream/` staging pre-images (`files/*-base-*.md`), staged proposals (`files/*.md`),
/// staging manifests (`manifest.json`), and `.dream/pending_l1_approval.json` under the store
/// lock so permanent local or remote `forget` leaves zero forgotten text behind on disk.
pub fn scrub_dream_staging_for_tombstone(
    root: &Path,
    tombstone: &ForgetTombstone,
    thread_scope: ThreadPurgeScope<'_>,
    bot_scope: BotPurgeScope<'_>,
) -> Result<u32, MemoryError> {
    let dream_dir = resolve_no_symlinks(root, Path::new(".dream"))?;
    if !dream_dir.exists() {
        return Ok(0);
    }
    let mut scrubbed = 0u32;

    // 1. Scrub `.dream/pending_l1_approval.json` (both envelope and legacy single-object form).
    let pending_rel = ".dream/pending_l1_approval.json";
    let pending_abs = resolve_no_symlinks(root, Path::new(pending_rel))?;
    if pending_abs.exists() {
        let raw = fs::read_to_string(&pending_abs)?;
        let mut val: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
            MemoryError::InvalidRequest(format!("corrupt {pending_rel} during forget scrub: {e}"))
        })?;
        let item_matches = |item: &serde_json::Value| -> bool {
            let logical = item
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("MEMORY.md");
            if !path_allowed_by_scopes(logical, thread_scope, bot_scope) {
                return false;
            }
            let proposed = item
                .get("proposedContent")
                .or_else(|| item.get("proposed_content"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let diff = item
                .get("unifiedDiff")
                .or_else(|| item.get("unified_diff"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            tombstone_matches_logical_and_text(tombstone, logical, proposed)
                || tombstone_matches_logical_and_text(tombstone, logical, diff)
        };
        if let Some(items) = val.get_mut("items").and_then(|v| v.as_array_mut()) {
            let before = items.len();
            items.retain(|it| !item_matches(it));
            let removed = before.saturating_sub(items.len());
            if removed > 0 {
                scrubbed = scrubbed.saturating_add(u32::try_from(removed).unwrap_or(u32::MAX));
                if items.is_empty() {
                    let _ = atomic_remove(root, Path::new(pending_rel))?;
                } else {
                    let bytes = serde_json::to_vec_pretty(&val)?;
                    atomic_write(root, Path::new(pending_rel), &bytes)?;
                }
            }
        } else if item_matches(&val) {
            scrubbed = scrubbed.saturating_add(1);
            let _ = atomic_remove(root, Path::new(pending_rel))?;
        }
    }

    // 2. Scrub `.dream/dream-*/` transactional staging directories (fail-closed on I/O or parse
    // errors, and sweep any unreferenced orphan `files/*.md` left behind by an interrupted scrub).
    let remove_file_fail_closed = |abs: &Path| -> Result<(), MemoryError> {
        match fs::remove_file(abs) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(MemoryError::Io(e)),
        }
    };
    let remove_dir_fail_closed = |abs: &Path| -> Result<(), MemoryError> {
        match fs::remove_dir_all(abs) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(MemoryError::Io(e)),
        }
    };

    for entry in fs::read_dir(&dream_dir)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        let Some(run_name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !run_name.starts_with("dream-") {
            continue;
        }
        let run_dir = entry.path();
        let manifest_rel = format!(".dream/{run_name}/manifest.json");
        let manifest_abs = resolve_no_symlinks(root, Path::new(&manifest_rel))?;
        let mut referenced_files: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        let mut dir_removed = false;

        match fs::read_to_string(&manifest_abs) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Staging dir without manifest.json is an aborted pre-commit directory whose
                // logical paths cannot be proven safe; remove it completely fail-closed.
                remove_dir_fail_closed(&run_dir)?;
                dir_removed = true;
                scrubbed = scrubbed.saturating_add(1);
            }
            Err(e) => return Err(MemoryError::Io(e)),
            Ok(raw) => {
                let mut manifest: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
                    MemoryError::InvalidRequest(format!(
                        "corrupt {manifest_rel} during forget scrub: {e}"
                    ))
                })?;
                let state = manifest
                    .get("state")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                let entries_arr = manifest
                    .get_mut("entries")
                    .and_then(|v| v.as_array_mut())
                    .ok_or_else(|| {
                        MemoryError::InvalidRequest(format!(
                            "corrupt {manifest_rel}: missing entries array"
                        ))
                    })?;

                let mut drop_indices = std::collections::BTreeSet::new();
                let mut dropped_families = std::collections::BTreeSet::new();

                for (idx, item) in entries_arr.iter().enumerate() {
                    let logical = item.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    if logical.is_empty()
                        || !path_allowed_by_scopes(logical, thread_scope, bot_scope)
                    {
                        continue;
                    }
                    let mut matched = tombstone.is_whole_path_tombstone()
                        && tombstone.path.as_deref() == Some(logical);
                    if !matched {
                        for key in ["stagedRel", "beforeRel"] {
                            if let Some(rel) = item.get(key).and_then(|v| v.as_str()) {
                                let abs = resolve_no_symlinks(&run_dir, Path::new(rel))?;
                                match fs::read_to_string(&abs) {
                                    Ok(text) => {
                                        if tombstone_matches_logical_and_text(
                                            tombstone, logical, &text,
                                        ) {
                                            matched = true;
                                            break;
                                        }
                                    }
                                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                                    Err(e) => return Err(MemoryError::Io(e)),
                                }
                            }
                        }
                    }
                    if !matched
                        && let Some(arch) = item.get("archiveEntries").and_then(|v| v.as_array())
                    {
                        for group in arch {
                            if let Some(lines) = group.as_array() {
                                let joined = lines
                                    .iter()
                                    .filter_map(|v| v.as_str())
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                if tombstone_matches_logical_and_text(tombstone, logical, &joined) {
                                    matched = true;
                                    break;
                                }
                            }
                        }
                    }
                    if matched {
                        drop_indices.insert(idx);
                        if let Some(fam) = item.get("family").and_then(|v| v.as_str()) {
                            dropped_families.insert(fam.to_owned());
                        }
                    }
                }

                if !drop_indices.is_empty() {
                    if !dropped_families.is_empty() {
                        for (idx, item) in entries_arr.iter().enumerate() {
                            let retire = item
                                .get("retire")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let fam = item.get("family").and_then(|v| v.as_str());
                            if retire && fam.is_some_and(|f| dropped_families.contains(f)) {
                                drop_indices.insert(idx);
                            }
                        }
                    }

                    scrubbed = scrubbed
                        .saturating_add(u32::try_from(drop_indices.len()).unwrap_or(u32::MAX));

                    // Remove staged proposal & base pre-image files BEFORE updating manifest.json
                    // (fail-closed on any delete error other than NotFound).
                    for &idx in &drop_indices {
                        if let Some(item) = entries_arr.get(idx) {
                            for key in ["stagedRel", "beforeRel"] {
                                if let Some(rel) = item.get(key).and_then(|v| v.as_str()) {
                                    let abs = resolve_no_symlinks(&run_dir, Path::new(rel))?;
                                    remove_file_fail_closed(&abs)?;
                                }
                            }
                        }
                    }

                    let surviving: Vec<serde_json::Value> = entries_arr
                        .iter()
                        .enumerate()
                        .filter(|(idx, _)| !drop_indices.contains(idx))
                        .map(|(_, v)| v.clone())
                        .collect();

                    if state == "staged" || surviving.is_empty() {
                        remove_dir_fail_closed(&run_dir)?;
                        dir_removed = true;
                    } else {
                        for item in &surviving {
                            for key in ["stagedRel", "beforeRel"] {
                                if let Some(rel) = item.get(key).and_then(|v| v.as_str()) {
                                    referenced_files.insert(rel.to_owned());
                                }
                            }
                        }
                        *entries_arr = surviving;
                        let bytes = serde_json::to_vec_pretty(&manifest)?;
                        atomic_write(root, Path::new(&manifest_rel), &bytes)?;
                    }
                } else {
                    for item in entries_arr.iter() {
                        for key in ["stagedRel", "beforeRel"] {
                            if let Some(rel) = item.get(key).and_then(|v| v.as_str()) {
                                referenced_files.insert(rel.to_owned());
                            }
                        }
                    }
                }
            }
        }

        // Sweep any orphan files in `<run_dir>/files/` not referenced by a surviving manifest entry.
        if !dir_removed {
            let files_dir = resolve_no_symlinks(&run_dir, Path::new("files"))?;
            if files_dir.is_dir() {
                for f_entry in fs::read_dir(&files_dir)? {
                    let f_entry = f_entry?;
                    let f_meta = fs::symlink_metadata(f_entry.path())?;
                    if f_meta.file_type().is_symlink() || !f_meta.is_file() {
                        continue;
                    }
                    let Some(fname) = f_entry.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    let rel = format!("files/{fname}");
                    if referenced_files.contains(&rel) {
                        continue;
                    }
                    let text = fs::read_to_string(f_entry.path())?;
                    if tombstone.is_whole_path_tombstone()
                        || text
                            .lines()
                            .any(|line| tombstone.matches_item(None, None, None, line))
                        || tombstone.matches_item(None, None, None, &text)
                    {
                        remove_file_fail_closed(&f_entry.path())?;
                        scrubbed = scrubbed.saturating_add(1);
                    }
                }
            }
        }
    }

    Ok(scrubbed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forget::ForgetTombstone;
    use goat2_contracts::MemoryForgetTarget;

    #[test]
    fn split_history_keeps_newest_10_and_all_pinned_entries() {
        let mut doc = String::from("# Playbook\n\n## Current\n- Active rule.\n\n## History\n");
        for i in 1..=14 {
            if i == 2 {
                doc.push_str("<!-- dream:pin -->\n");
            }
            doc.push_str(&format!("- [2026-12-{i:02}] Historical entry {i}.\n"));
        }
        let (trimmed, overflow) =
            split_history_for_archival(&doc, MEMORY_ACTIVE_HISTORY_MAX_ENTRIES);
        // 14 total: 1 pinned (#2) + 13 non-pinned -> oldest 3 non-pinned (#1, #3, #4) overflow!
        assert_eq!(overflow.len(), 3);
        assert!(overflow[0][0].contains("entry 1."));
        assert!(overflow[1][0].contains("entry 3."));
        assert!(overflow[2][0].contains("entry 4."));
        assert!(trimmed.contains("<!-- dream:pin -->"));
        assert!(trimmed.contains("entry 2."));
        assert!(trimmed.contains("entry 5."));
        assert!(trimmed.contains("entry 14."));
        assert!(!trimmed.contains("entry 1."));
        assert!(!trimmed.contains("entry 3."));
        assert!(!trimmed.contains("entry 4."));
    }

    #[test]
    fn append_entries_is_idempotent_cap_checked_and_scrubbed_by_forget() {
        let dir = tempfile::tempdir().unwrap();
        let e1 = vec!["- [2026-12-01] Old alpha fact.".to_owned()];
        let e2 = vec!["- [2026-12-02] Old beta secret-free fact.".to_owned()];
        let added = append_entries_to_archive(
            dir.path(),
            "playbooks/x.com.md",
            &[e1.clone(), e2.clone()],
            &[],
        )
        .unwrap();
        assert_eq!(added, 2);
        // Replay is idempotent.
        let added_again = append_entries_to_archive(
            dir.path(),
            "playbooks/x.com.md",
            std::slice::from_ref(&e1),
            &[],
        )
        .unwrap();
        assert_eq!(added_again, 0);

        // Fail-closed cap check refuses oversized append instead of silently dropping entries.
        let huge = vec![format!("- {}", "x".repeat(400))];
        let err =
            append_entries_to_archive_with_cap(dir.path(), "playbooks/x.com.md", &[huge], &[], 256)
                .unwrap_err();
        assert!(matches!(err, MemoryError::FileTooLarge { .. }));

        // Forget scrubs matching entry while preserving unrelated archived entries.
        let ts = ForgetTombstone::from_target(
            &MemoryForgetTarget {
                tombstone_id: "ts-archive-1".to_owned(),
                path: Some("playbooks/x.com.md".to_owned()),
                memory_id: None,
                source_id: None,
                sentence: Some("Old alpha fact".to_owned()),
            },
            "2026-12-22T00:00:00Z".to_owned(),
            "user".to_owned(),
        );
        let scrubbed =
            scrub_archive_for_tombstone(dir.path(), &ts, ThreadPurgeScope::All, BotPurgeScope::All)
                .unwrap();
        assert_eq!(scrubbed, 1);
        let after = fs::read_to_string(dir.path().join(".archive/playbooks/x.com.md")).unwrap();
        assert!(!after.contains("Old alpha fact"));
        assert!(after.contains("Old beta secret-free fact"));

        // Attempting to re-archive the forgotten entry is blocked fail-closed.
        let re_added =
            append_entries_to_archive(dir.path(), "playbooks/x.com.md", &[e1], &[ts]).unwrap();
        assert_eq!(re_added, 0);
    }

    #[test]
    fn scrub_archive_respects_thread_and_bot_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let entry = vec!["- [2026-12-01] Sensitive shared phrase.".to_owned()];
        append_entries_to_archive(
            dir.path(),
            "threads/t1.md",
            std::slice::from_ref(&entry),
            &[],
        )
        .unwrap();
        append_entries_to_archive(
            dir.path(),
            "threads/t2.md",
            std::slice::from_ref(&entry),
            &[],
        )
        .unwrap();
        append_entries_to_archive(
            dir.path(),
            "bots/b1/MEMORY.md",
            std::slice::from_ref(&entry),
            &[],
        )
        .unwrap();
        append_entries_to_archive(
            dir.path(),
            "bots/b2/MEMORY.md",
            std::slice::from_ref(&entry),
            &[],
        )
        .unwrap();

        let ts = ForgetTombstone::from_target(
            &MemoryForgetTarget {
                tombstone_id: "ts-archive-2".to_owned(),
                path: None,
                memory_id: None,
                source_id: None,
                sentence: Some("Sensitive shared phrase".to_owned()),
            },
            "2026-12-22T00:00:00Z".to_owned(),
            "user".to_owned(),
        );
        let scrubbed = scrub_archive_for_tombstone(
            dir.path(),
            &ts,
            ThreadPurgeScope::OnlyThread("t1"),
            BotPurgeScope::OnlyBot("b1"),
        )
        .unwrap();
        assert_eq!(scrubbed, 2);
        assert!(!dir.path().join(".archive/threads/t1.md").exists());
        assert!(dir.path().join(".archive/threads/t2.md").exists());
        assert!(!dir.path().join(".archive/bots/b1/MEMORY.md").exists());
        assert!(dir.path().join(".archive/bots/b2/MEMORY.md").exists());
    }
}
