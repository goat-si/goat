//! Partial patch operations (`append_current`, `edits`, `move_to_history`, `remove_lines`)
//! for `memory_edit`.

use super::super::*;

/// One exact unique search-and-replace patch inside a memory page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryTextEdit {
    pub old_text: String,
    pub new_text: String,
}

/// Atomic supersession operation moving a `## Current` bullet into `## History` (optionally
/// replacing it in place inside `## Current`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryMoveToHistory {
    pub old_text: String,
    #[serde(default)]
    pub history_entry: Option<String>,
    #[serde(default)]
    pub replacement: Option<String>,
}

/// Partial patch payload for `memory_edit` (alternative to full-file `content` replacement).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryPatchRequest {
    pub append_current: Vec<String>,
    pub edits: Vec<MemoryTextEdit>,
    pub move_to_history: Vec<MemoryMoveToHistory>,
    /// Exact unique active bullets/lines outside `## History` to prune/delete directly (refuses
    /// pinned lines and ambiguous duplicate matches; cleans attached non-pinned metadata comments).
    pub remove_lines: Vec<String>,
}

impl MemoryPatchRequest {
    pub fn is_empty(&self) -> bool {
        self.append_current.is_empty()
            && self.edits.is_empty()
            && self.move_to_history.is_empty()
            && self.remove_lines.is_empty()
    }
}

pub(super) fn scrub_secret_lines(raw: &str) -> String {
    raw.lines()
        .map(|line| {
            if scan_for_secrets_and_pii(line).is_err() {
                "[redacted]"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn normalize_markdown_trailing_newline(content: &str) -> String {
    let trimmed = content.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

fn find_history_heading_byte_offset(content: &str) -> Option<usize> {
    let mut offset = 0usize;
    for line in content.split_inclusive('\n') {
        if line.trim() == "## History" {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

fn ensure_bullet_prefix(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        trimmed.to_owned()
    } else {
        format!("- {trimmed}")
    }
}

fn title_from_memory_path(path: &str) -> String {
    match path {
        "USER.md" => "User Profile".to_owned(),
        "MEMORY.md" => "Global Operating Rules".to_owned(),
        _ => {
            let stem = path
                .rsplit('/')
                .next()
                .unwrap_or(path)
                .strip_suffix(".md")
                .unwrap_or(path);
            let words: Vec<String> = stem
                .split(['-', '_'])
                .filter(|w| !w.is_empty())
                .map(|w| {
                    let mut chars = w.chars();
                    match chars.next() {
                        Some(first) => {
                            let mut s = first.to_uppercase().to_string();
                            s.push_str(chars.as_str());
                            s
                        }
                        None => String::new(),
                    }
                })
                .collect();
            if words.is_empty() {
                "Memory".to_owned()
            } else {
                words.join(" ")
            }
        }
    }
}

pub(super) fn apply_memory_patch(
    path: &str,
    current: &str,
    patch: &MemoryPatchRequest,
) -> Result<String, String> {
    let mut working = current.to_owned();
    let is_l1 = matches!(path, "USER.md" | "MEMORY.md");

    // 1. Atomic move_to_history operations (strictly outside ## History).
    for item in &patch.move_to_history {
        let old = item.old_text.as_str();
        if old.trim().is_empty() {
            return Err("move_to_history.old_text must not be empty".to_owned());
        }
        let history_offset = find_history_heading_byte_offset(&working).unwrap_or(working.len());
        let active_slice = &working[..history_offset];
        let matches: Vec<(usize, &str)> = active_slice.match_indices(old).collect();
        if matches.is_empty() {
            return Err(format!(
                "move_to_history.old_text not found outside ## History in {path}"
            ));
        }
        if matches.len() > 1 {
            return Err(format!(
                "move_to_history.old_text matched {} places in {path}; include more surrounding context",
                matches.len()
            ));
        }
        let match_start = matches[0].0;
        let match_end = match_start + old.len();
        let mut updated_active = String::with_capacity(active_slice.len());
        if let Some(replacement) = item
            .replacement
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            updated_active.push_str(&active_slice[..match_start]);
            updated_active.push_str(replacement);
            updated_active.push_str(&active_slice[match_end..]);
        } else {
            let mut prefix = &active_slice[..match_start];
            let mut suffix = &active_slice[match_end..];
            // If we removed an entire standalone line, eat one adjacent newline so no orphan blank line remains.
            if (prefix.is_empty() || prefix.ends_with('\n')) && suffix.starts_with('\n') {
                suffix = &suffix[1..];
            } else if prefix.ends_with('\n') && suffix.is_empty() {
                prefix = &prefix[..prefix.len() - 1];
            }
            updated_active.push_str(prefix);
            updated_active.push_str(suffix);
        }

        let history_line = ensure_bullet_prefix(
            item.history_entry
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(old),
        );
        let history_part = &working[history_offset..];
        let already_in_history = history_part
            .lines()
            .any(|l| l.trim() == history_line.as_str());
        let mut rebuilt = updated_active;
        if history_part.is_empty() {
            let trimmed_end = rebuilt.trim_end_matches('\n');
            rebuilt = if trimmed_end.is_empty() {
                format!("## History\n{history_line}\n")
            } else {
                format!("{trimmed_end}\n\n## History\n{history_line}\n")
            };
        } else {
            if !rebuilt.is_empty() && !rebuilt.ends_with('\n') {
                rebuilt.push('\n');
            }
            rebuilt.push_str(history_part);
            if !already_in_history {
                if !rebuilt.ends_with('\n') {
                    rebuilt.push('\n');
                }
                rebuilt.push_str(&history_line);
                rebuilt.push('\n');
            }
        }
        working = rebuilt;
    }

    // 1b. Direct fearless pruning (`remove_lines`, strictly outside ## History, refusing pins and
    //     ambiguous duplicate matches, cleanly dropping multi-line bullet continuations and
    //     immediately preceding non-pinned metadata comments).
    for needle in &patch.remove_lines {
        let target = needle.as_str();
        if target.trim().is_empty() {
            return Err("remove_lines entry must not be empty".to_owned());
        }
        let history_offset = find_history_heading_byte_offset(&working).unwrap_or(working.len());
        let active_slice = &working[..history_offset];
        let matches: Vec<(usize, &str)> = active_slice.match_indices(target).collect();
        if matches.is_empty() {
            return Err(format!(
                "remove_lines entry not found outside ## History in {path}"
            ));
        }
        if matches.len() > 1 {
            return Err(format!(
                "remove_lines entry matched {} places in {path}; include more surrounding context",
                matches.len()
            ));
        }
        let mut match_start = matches[0].0;
        let mut match_end = match_start + target.len();
        // Expand to full line boundaries so removing a partial bullet line never leaves debris.
        let line_start = active_slice[..match_start]
            .rfind('\n')
            .map_or(0, |pos| pos + 1);
        let line_end = active_slice[match_end..]
            .find('\n')
            .map_or(active_slice.len(), |rel| match_end + rel);
        let matched_block = &active_slice[line_start..line_end];

        // Check immediately preceding line for a pin comment or removable metadata comment.
        let prev_line_range = if line_start > 0 {
            let before_nl = line_start - 1;
            let prev_start = active_slice[..before_nl]
                .rfind('\n')
                .map_or(0, |pos| pos + 1);
            Some((prev_start, before_nl))
        } else {
            None
        };
        let prev_line = prev_line_range.map(|(s, e)| active_slice[s..e].trim());
        if is_bullet_pinned(prev_line, matched_block) {
            return Err(format!(
                "remove_lines cannot delete pinned content in {path}"
            ));
        }

        // If removing a bullet, also consume indented continuation lines (checking none are pinned).
        let mut block_end = line_end;
        if is_bullet_line(matched_block) {
            while block_end < active_slice.len() {
                let next_start = block_end + 1;
                if next_start >= active_slice.len() {
                    break;
                }
                let next_end = active_slice[next_start..]
                    .find('\n')
                    .map_or(active_slice.len(), |rel| next_start + rel);
                let next_line = &active_slice[next_start..next_end];
                let next_t = next_line.trim();
                if next_t.is_empty()
                    || next_t.starts_with("<!--")
                    || next_t.starts_with('#')
                    || is_bullet_line(next_line)
                    || (!next_line.starts_with(' ') && !next_line.starts_with('\t'))
                {
                    break;
                }
                if is_bullet_pinned(None, next_line) {
                    return Err(format!(
                        "remove_lines cannot delete pinned continuation line in {path}"
                    ));
                }
                block_end = next_end;
            }
        }
        match_start = line_start;
        match_end = block_end;

        // Also drop an immediately preceding non-pinned metadata comment (`<!-- fact:... -->`,
        // `<!-- mem:... -->`, `<!-- dream:l1 ... -->`) attached to this removed bullet.
        if let Some((prev_start, _)) = prev_line_range
            && let Some(prev_trimmed) = prev_line
            && (prev_trimmed.starts_with("<!-- fact:")
                || prev_trimmed.starts_with("<!-- mem:")
                || prev_trimmed.starts_with("<!-- dream:l1"))
            && prev_trimmed.ends_with("-->")
            && !is_bullet_pinned(Some(prev_trimmed), "")
        {
            match_start = prev_start;
        }

        let mut prefix = &active_slice[..match_start];
        let mut suffix = &active_slice[match_end..];
        if (prefix.is_empty() || prefix.ends_with('\n')) && suffix.starts_with('\n') {
            suffix = &suffix[1..];
        } else if prefix.ends_with('\n') && suffix.is_empty() {
            prefix = &prefix[..prefix.len() - 1];
        }
        let mut rebuilt = String::with_capacity(working.len());
        rebuilt.push_str(prefix);
        rebuilt.push_str(suffix);
        rebuilt.push_str(&working[history_offset..]);
        working = rebuilt;
    }

    // 2. Sequential exact unique search-and-replace patches (strictly outside ## History so
    //    historical entries cannot be tampered with in place).
    for edit in &patch.edits {
        if edit.old_text.is_empty() {
            return Err("edits.old_text must not be empty".to_owned());
        }
        let history_offset = find_history_heading_byte_offset(&working).unwrap_or(working.len());
        let active_slice = &working[..history_offset];
        let matches: Vec<(usize, &str)> = active_slice.match_indices(&edit.old_text).collect();
        if matches.is_empty() {
            if working[history_offset..].contains(&edit.old_text) {
                return Err(format!(
                    "edits cannot rewrite ## History entries in {path}; active history is auto-archived beyond 10 entries"
                ));
            }
            return Err(format!("edits.old_text not found in {path}"));
        }
        if matches.len() > 1 {
            return Err(format!(
                "edits.old_text matched {} places in {path}; include more surrounding context",
                matches.len()
            ));
        }
        let start = matches[0].0;
        let end = start + edit.old_text.len();
        let mut next = String::with_capacity(working.len() + edit.new_text.len());
        next.push_str(&working[..start]);
        next.push_str(&edit.new_text);
        next.push_str(&working[end..]);
        working = next;
    }

    // 3. Idempotent append_current bullets (L1 appends before ## History without inventing ## Current;
    //    topic pages append into ## Current).
    if !patch.append_current.is_empty() {
        let mut existing_keys: BTreeSet<String> = working
            .lines()
            .filter(|l| is_bullet_line(l))
            .map(|l| canonical_dedup_key(strip_bullet_metadata(l)))
            .filter(|k| !k.is_empty())
            .collect();
        let mut to_append: Vec<String> = Vec::new();
        for raw in &patch.append_current {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let bullet = ensure_bullet_prefix(trimmed);
            let key = canonical_dedup_key(strip_bullet_metadata(&bullet));
            if !key.is_empty() && !existing_keys.insert(key) {
                continue;
            }
            to_append.push(bullet);
        }
        if !to_append.is_empty() {
            let block = format!("{}\n", to_append.join("\n"));
            if is_l1 {
                if working.trim().is_empty() {
                    working = format!("# {}\n\n{block}", title_from_memory_path(path));
                } else if let Some(hist_pos) = find_history_heading_byte_offset(&working) {
                    let before = working[..hist_pos].trim_end_matches('\n');
                    let after = &working[hist_pos..];
                    working = if before.is_empty() {
                        format!("{block}\n{after}")
                    } else {
                        format!("{before}\n{block}\n{after}")
                    };
                } else {
                    let trimmed_end = working.trim_end_matches('\n');
                    working = format!("{trimmed_end}\n{block}");
                }
            } else if working.trim().is_empty() {
                working = format!("# {}\n\n## Current\n{block}", title_from_memory_path(path));
            } else {
                // Find `## Current` and insert right before the next `## ` section (or EOF).
                let mut offset = 0usize;
                let mut current_sec_end: Option<usize> = None;
                let mut in_current = false;
                for line in working.split_inclusive('\n') {
                    let lt = line.trim();
                    if lt.starts_with("## ") && !lt.starts_with("###") {
                        if in_current {
                            current_sec_end = Some(offset);
                            break;
                        }
                        if lt == "## Current" {
                            in_current = true;
                        }
                    }
                    offset += line.len();
                }
                if in_current {
                    let insert_at = current_sec_end.unwrap_or(working.len());
                    let before = working[..insert_at].trim_end_matches('\n');
                    let after = &working[insert_at..];
                    working = if after.is_empty() {
                        format!("{before}\n{block}")
                    } else {
                        format!("{before}\n{block}\n{after}")
                    };
                } else if let Some(hist_pos) = find_history_heading_byte_offset(&working) {
                    let before = working[..hist_pos].trim_end_matches('\n');
                    let after = &working[hist_pos..];
                    working = format!("{before}\n\n## Current\n{block}\n{after}");
                } else {
                    let trimmed_end = working.trim_end_matches('\n');
                    working = format!("{trimmed_end}\n\n## Current\n{block}");
                }
            }
        }
    }

    Ok(working)
}
