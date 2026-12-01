//! Full multi-layer memory forget, tombstone persistence (`forgotten.jsonl`), and anti-resurrection.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use goat2_contracts::{MemoryForgetTarget, MemoryHlc};
use serde::{Deserialize, Serialize};

use crate::MemoryError;
use crate::episodic::EpisodicRecord;
use crate::history::scrub_all_history;
use crate::io::{atomic_remove, atomic_write, safe_read_to_string};
use crate::paths::{
    FORGOTTEN_PATH, L1_FILES, conflict_target_slug, path_to_slug, resolve_no_symlinks,
};

/// One durable tombstone line stored in `forgotten.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgetTombstone {
    pub tombstone_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// For a path-only forget, the SHA-256 of the purged file content so anti-resurrection blocks
    /// only re-inserting that forgotten content rather than permanently bricking future writes to
    /// the path (e.g. `MEMORY.md`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    /// Causal HLC stamp of the forget op (used to reject pre-forget stale remote Puts even
    /// after a newer post-forget write replaces the path's LWW record).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hlc: Option<MemoryHlc>,
    /// Origin device ID of the forget op, paired with `hlc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    pub at: String,
    pub actor: String,
}

impl ForgetTombstone {
    pub fn to_target(&self) -> MemoryForgetTarget {
        MemoryForgetTarget {
            tombstone_id: self.tombstone_id.clone(),
            memory_id: self.memory_id.clone(),
            sentence: self.sentence.clone(),
            source_id: self.source_id.clone(),
            path: self.path.clone(),
        }
    }

    pub fn from_target(target: &MemoryForgetTarget, at: String, actor: String) -> Self {
        Self {
            tombstone_id: target.tombstone_id.clone(),
            memory_id: target.memory_id.clone(),
            sentence: target.sentence.clone(),
            source_id: target.source_id.clone(),
            path: target.path.clone(),
            content_sha256: None,
            hlc: None,
            origin: None,
            at,
            actor,
        }
    }

    pub fn has_selector(&self) -> bool {
        self.memory_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || self
                .sentence
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || self
                .source_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || self.path.as_deref().is_some_and(|s| !s.trim().is_empty())
    }

    /// True if this tombstone targets an entire path (with no narrower selector).
    pub fn is_whole_path_tombstone(&self) -> bool {
        self.path.is_some()
            && self.memory_id.is_none()
            && self.sentence.is_none()
            && self.source_id.is_none()
    }

    /// Checks whether a candidate text/metadata tuple is forbidden by this tombstone.
    pub fn matches_item(
        &self,
        path: Option<&str>,
        memory_id: Option<&str>,
        source_id: Option<&str>,
        text: &str,
    ) -> bool {
        if let Some(tp) = &self.path {
            if self.is_whole_path_tombstone() {
                if path != Some(tp.as_str()) {
                    return false;
                }
                // Suppress re-inserting the exact forgotten content, never permanently bricking
                // unrelated future writes to the same path (e.g. `MEMORY.md`).
                if let Some(ref hash) = self.content_sha256 {
                    return crate::io::sha256_hex(text.as_bytes()) == *hash;
                }
                return false;
            }
            if let Some(p) = path
                && p != tp
                && conflict_target_slug(p) != Some(path_to_slug(tp).as_str())
            {
                // Narrower selector scoped to a specific path: check path match first.
                return false;
            }
        }
        if let Some(mid) = &self.memory_id
            && (memory_id == Some(mid.as_str()) || contains_memory_marker(text, mid))
        {
            return true;
        }
        if let Some(sid) = &self.source_id
            && (source_id == Some(sid.as_str()) || contains_source_marker(text, sid))
        {
            return true;
        }
        if let Some(sent) = &self.sentence {
            let needle = normalize_ws(sent);
            if !needle.is_empty() && normalize_ws(text).contains(&needle) {
                return true;
            }
        }
        false
    }
}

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

/// Appends `tombstone` to `forgotten.jsonl` if no identical `tombstone_id` already exists.
/// Returns `true` if newly appended.
pub fn append_tombstone(root: &Path, tombstone: &ForgetTombstone) -> Result<bool, MemoryError> {
    let mut existing = read_tombstones(root)?;
    if existing
        .iter()
        .any(|t| t.tombstone_id == tombstone.tombstone_id)
    {
        return Ok(false);
    }
    existing.push(tombstone.clone());
    write_tombstones(root, &existing)?;
    Ok(true)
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
        if let Ok(ts) = serde_json::from_str::<ForgetTombstone>(trimmed)
            && seen.insert(ts.tombstone_id.clone())
        {
            existing.push(ts.clone());
            newly_added.push(ts);
        }
    }
    if !newly_added.is_empty() {
        write_tombstones(root, &existing)?;
    }
    Ok(newly_added)
}

fn write_tombstones(root: &Path, tombstones: &[ForgetTombstone]) -> Result<(), MemoryError> {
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
    tombstones
        .iter()
        .find(|ts| ts.matches_item(path, memory_id, source_id, text))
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
                    && crate::io::sha256_hex(cur.as_bytes()) == *forgotten_sha
                {
                    return None;
                }
                continue;
            }
            if logical_path != tp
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

/// Summary of filesystem/history purge performed by `purge_files_and_history`.
#[derive(Debug, Default)]
pub struct FilePurgeOutcome {
    pub removed_files: Vec<String>,
    pub updated_files: Vec<String>,
    pub removed_conflicts: u32,
    pub scrubbed_history_entries: u32,
    pub touched_episodic_dates: BTreeSet<String>,
}

/// Which private `threads/*.md` files a forget pass may inspect and purge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadPurgeScope<'a> {
    /// Local UI/owner forget: may purge across all local threads.
    All,
    /// Local MCP thread caller: may only inspect its own `threads/<tid>.md`.
    OnlyThread(&'a str),
    /// Remote synced forget from another device: never touches local device-private `threads/*.md`.
    None,
}

/// Purges every matching file, episodic shard, conflict file, and `.history/*.jsonl` entry
/// across the memory store according to `thread_scope`.
///
/// When `preserve_canonical_path` is `Some(p)`, a whole-path tombstone will not remove that
/// canonical file (used when a strictly newer distinct LWW write already superseded an older
/// remote whole-path forget, preserving Forget/Put commutation across devices).
pub fn purge_files_and_history(
    root: &Path,
    tombstone: &ForgetTombstone,
    thread_scope: ThreadPurgeScope<'_>,
    preserve_canonical_path: Option<&str>,
) -> Result<FilePurgeOutcome, MemoryError> {
    let mut outcome = FilePurgeOutcome::default();
    let allowed_thread_file = match thread_scope {
        ThreadPurgeScope::OnlyThread(tid) => Some(format!("threads/{tid}.md")),
        _ => None,
    };
    let allowed_thread_slug = allowed_thread_file.as_deref().map(path_to_slug);

    // 1. Collect all user-visible markdown files (L1 + scoped pages) and conflict files.
    let mut md_files = Vec::new();
    for &l1 in L1_FILES {
        if resolve_no_symlinks(root, Path::new(l1))?.exists() {
            md_files.push((l1.to_owned(), false));
        }
    }
    for dir_name in [
        "projects", "concepts", "agent", "people", "sites", "threads",
    ] {
        if dir_name == "threads" && matches!(thread_scope, ThreadPurgeScope::None) {
            continue;
        }
        let dir = resolve_no_symlinks(root, Path::new(dir_name))?;
        if dir.exists() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.ends_with(".md") && !name.starts_with('.') {
                    let rel = format!("{dir_name}/{name}");
                    if dir_name == "threads"
                        && let Some(ref own) = allowed_thread_file
                        && rel != *own
                    {
                        continue;
                    }
                    md_files.push((rel, false));
                }
            }
        }
    }

    // Conflict files: conflicts/<slug>/<file>.md
    let conflicts_dir = resolve_no_symlinks(root, Path::new("conflicts"))?;
    if conflicts_dir.exists() {
        for slug_entry in fs::read_dir(&conflicts_dir)? {
            let slug_entry = slug_entry?;
            if !slug_entry.file_type()?.is_dir() {
                continue;
            }
            let Some(slug) = slug_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if slug.starts_with('.') {
                continue;
            }
            for file_entry in fs::read_dir(slug_entry.path())? {
                let file_entry = file_entry?;
                let Some(fname) = file_entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if fname.ends_with(".md") && !fname.starts_with('.') {
                    md_files.push((format!("conflicts/{slug}/{fname}"), true));
                }
            }
        }
    }

    // Process markdown + conflict files.
    for (rel_path, is_conflict) in md_files {
        // Whole-path match?
        if tombstone.is_whole_path_tombstone() {
            if let Some(tp) = &tombstone.path {
                if !is_conflict && preserve_canonical_path == Some(rel_path.as_str()) {
                    continue;
                }
                let path_match = rel_path == *tp
                    || (is_conflict
                        && conflict_target_slug(&rel_path) == Some(path_to_slug(tp).as_str()));
                if path_match {
                    if is_conflict && preserve_canonical_path.is_some() {
                        // When a newer write already superseded this whole-path forget, only
                        // remove conflict files whose content matches the forgotten hash.
                        if let Some(ref forgotten_sha) = tombstone.content_sha256
                            && let Some(content) = safe_read_to_string(root, Path::new(&rel_path))?
                            && crate::io::sha256_hex(content.as_bytes()) != *forgotten_sha
                        {
                            continue;
                        }
                    }
                    if atomic_remove(root, Path::new(&rel_path))? {
                        if is_conflict {
                            outcome.removed_conflicts = outcome.removed_conflicts.saturating_add(1);
                        }
                        outcome.removed_files.push(rel_path);
                    }
                    continue;
                }
            }
            continue;
        }

        // If tombstone scopes a narrower selector to a specific path, skip unrelated files.
        if let Some(tp) = &tombstone.path
            && rel_path != *tp
            && !(is_conflict && conflict_target_slug(&rel_path) == Some(path_to_slug(tp).as_str()))
        {
            continue;
        }

        let Some(raw) = safe_read_to_string(root, Path::new(&rel_path))? else {
            continue;
        };
        let (scrubbed, changed) = scrub_markdown_for_tombstone(&raw, tombstone);
        if !changed {
            continue;
        }
        if !has_substantive_markdown_content(&scrubbed) {
            if atomic_remove(root, Path::new(&rel_path))? {
                if is_conflict {
                    outcome.removed_conflicts = outcome.removed_conflicts.saturating_add(1);
                }
                outcome.removed_files.push(rel_path);
            }
        } else {
            atomic_write(root, Path::new(&rel_path), scrubbed.as_bytes())?;
            outcome.updated_files.push(rel_path);
        }
    }

    // 2. Process episodic shards: episodic/YYYY-MM-DD/<device>.jsonl
    let episodic_dir = resolve_no_symlinks(root, Path::new("episodic"))?;
    if episodic_dir.exists() {
        for date_entry in fs::read_dir(&episodic_dir)? {
            let date_entry = date_entry?;
            if !date_entry.file_type()?.is_dir() {
                continue;
            }
            let Some(date) = date_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if date.starts_with('.') {
                continue;
            }
            for shard_entry in fs::read_dir(date_entry.path())? {
                let shard_entry = shard_entry?;
                let Some(fname) = shard_entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !fname.ends_with(".jsonl") || fname.starts_with('.') {
                    continue;
                }
                let rel_path = format!("episodic/{date}/{fname}");
                let Some(raw) = safe_read_to_string(root, Path::new(&rel_path))? else {
                    continue;
                };

                if tombstone.is_whole_path_tombstone()
                    && tombstone.path.as_deref() == Some(rel_path.as_str())
                {
                    if atomic_remove(root, Path::new(&rel_path))? {
                        outcome.removed_files.push(rel_path);
                        outcome.touched_episodic_dates.insert(date.clone());
                    }
                    continue;
                }

                let mut kept_lines = Vec::new();
                let mut changed = false;
                for line in raw.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<EpisodicRecord>(trimmed) {
                        Ok(rec) => {
                            let matched = tombstone.matches_item(
                                rec.path.as_deref().or(Some(rel_path.as_str())),
                                Some(&rec.id),
                                rec.source_id.as_deref(),
                                &rec.text,
                            );
                            if matched {
                                changed = true;
                            } else {
                                kept_lines.push(trimmed.to_owned());
                            }
                        }
                        Err(_) => {
                            if tombstone.matches_item(Some(&rel_path), None, None, trimmed) {
                                changed = true;
                            } else {
                                kept_lines.push(trimmed.to_owned());
                            }
                        }
                    }
                }

                if changed {
                    outcome.touched_episodic_dates.insert(date.clone());
                    if kept_lines.is_empty() {
                        if atomic_remove(root, Path::new(&rel_path))? {
                            outcome.removed_files.push(rel_path);
                        }
                    } else {
                        let mut out = kept_lines.join("\n");
                        out.push('\n');
                        atomic_write(root, Path::new(&rel_path), out.as_bytes())?;
                        outcome.updated_files.push(rel_path);
                    }
                }
            }
        }
    }

    // 3. Scrub `.history/*.jsonl`
    let target_slug = tombstone.path.as_deref().map(path_to_slug);
    outcome.scrubbed_history_entries = scrub_all_history(root, |slug, entry| {
        if slug.starts_with("threads__") {
            match thread_scope {
                ThreadPurgeScope::None => return false,
                ThreadPurgeScope::OnlyThread(_) if allowed_thread_slug.as_deref() != Some(slug) => {
                    return false;
                }
                _ => {}
            }
        }
        if tombstone.is_whole_path_tombstone() {
            if target_slug.as_deref() != Some(slug) {
                return false;
            }
            if preserve_canonical_path.is_some()
                && let Some(ref forgotten_sha) = tombstone.content_sha256
            {
                return crate::io::sha256_hex(entry.content.as_bytes()) == *forgotten_sha;
            }
            return true;
        }
        if let Some(ref ts_slug) = target_slug
            && slug != ts_slug
        {
            return false;
        }
        tombstone.matches_item(None, None, entry.source.as_deref(), &entry.content)
    })?;

    outcome.removed_files.sort();
    outcome.updated_files.sort();
    Ok(outcome)
}

/// Scrubs matching blocks or lines from markdown content according to `tombstone`.
/// Returns `(new_content, changed)`.
pub fn scrub_markdown_for_tombstone(content: &str, tombstone: &ForgetTombstone) -> (String, bool) {
    let lines: Vec<&str> = content.lines().collect();
    let mut keep: Vec<bool> = vec![true; lines.len()];
    let mut changed = false;

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        // Structured memory block: `<!-- mem:<id> [src:<src>] -->` followed by body lines.
        if trimmed.starts_with("<!-- mem:") && trimmed.ends_with("-->") {
            let block_end = find_block_end(&lines, i);
            let block_text = lines[i..block_end].join("\n");
            let block_matches = tombstone
                .memory_id
                .as_deref()
                .is_some_and(|mid| contains_memory_marker(trimmed, mid))
                || tombstone
                    .source_id
                    .as_deref()
                    .is_some_and(|sid| contains_source_marker(trimmed, sid))
                || tombstone.sentence.as_deref().is_some_and(|sent| {
                    let n = normalize_ws(sent);
                    !n.is_empty() && normalize_ws(&block_text).contains(&n)
                });
            if block_matches {
                for slot in &mut keep[i..block_end] {
                    *slot = false;
                }
                changed = true;
                i = block_end;
                continue;
            }
        }

        // Plain line match (memory_id, source_id, or sentence).
        let line_matches = tombstone
            .memory_id
            .as_deref()
            .is_some_and(|mid| contains_memory_marker(line, mid))
            || tombstone
                .source_id
                .as_deref()
                .is_some_and(|sid| contains_source_marker(line, sid))
            || tombstone.sentence.as_deref().is_some_and(|sent| {
                let n = normalize_ws(sent);
                !n.is_empty() && normalize_ws(line).contains(&n)
            });

        if line_matches {
            keep[i] = false;
            changed = true;
            // If immediately preceded by a `<!-- mem:... -->` comment line, remove it if orphaned.
            if i > 0 && lines[i - 1].trim().starts_with("<!-- mem:") {
                keep[i - 1] = false;
            }
        }

        i += 1;
    }

    if !changed {
        return (content.to_owned(), false);
    }

    let kept: Vec<&str> = lines
        .into_iter()
        .zip(keep)
        .filter_map(|(l, k)| k.then_some(l))
        .collect();

    // Collapse excessive leading/trailing blank lines cleanly.
    let mut out = kept.join("\n").trim().to_owned();
    if !out.is_empty() {
        out.push('\n');
    }
    (out, true)
}

fn find_block_end(lines: &[&str], start: usize) -> usize {
    let mut j = start + 1;
    while j < lines.len() {
        let t = lines[j].trim();
        if t.is_empty() || t.starts_with("<!-- mem:") || t.starts_with('#') {
            break;
        }
        j += 1;
    }
    j
}

pub fn contains_memory_marker(text: &str, memory_id: &str) -> bool {
    let needle = format!("mem:{memory_id}");
    find_delimited_token(text, &needle)
}

pub fn contains_source_marker(text: &str, source_id: &str) -> bool {
    let needle = format!("src:{source_id}");
    find_delimited_token(text, &needle)
}

fn find_delimited_token(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let before_ok = abs == 0
            || !haystack[..abs]
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        let after_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn has_substantive_markdown_content(content: &str) -> bool {
    content.lines().any(|line| {
        let t = line.trim();
        !t.is_empty() && !t.starts_with('#')
    })
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Checks whether a serialized `MemorySyncOp` payload matches `tombstone` (for unACKed op purge).
pub fn op_matches_tombstone(path: &str, body: Option<&str>, tombstone: &ForgetTombstone) -> bool {
    if tombstone.is_whole_path_tombstone() {
        if let Some(tp) = &tombstone.path {
            return path == tp || conflict_target_slug(path) == Some(path_to_slug(tp).as_str());
        }
        return false;
    }
    if let Some(tp) = &tombstone.path
        && path != tp
        && conflict_target_slug(path) != Some(path_to_slug(tp).as_str())
    {
        return false;
    }
    let body_text = body.unwrap_or("");
    tombstone.matches_item(Some(path), None, None, body_text)
}
