use super::*;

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

        // Structured memory block: `<!-- mem:<id> ... -->` or `<!-- fact:... -->` followed by body lines.
        if (trimmed.starts_with("<!-- mem:") || trimmed.starts_with("<!-- fact:"))
            && trimmed.ends_with("-->")
        {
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
                || tombstone.matches_text_selector(&block_text);
            if block_matches {
                for slot in &mut keep[i..block_end] {
                    *slot = false;
                }
                changed = true;
                i = block_end;
                continue;
            }
        }

        // Plain line match (memory_id, source_id, salted shingles, or legacy sentence).
        let line_matches = tombstone
            .memory_id
            .as_deref()
            .is_some_and(|mid| contains_memory_marker(line, mid))
            || tombstone
                .source_id
                .as_deref()
                .is_some_and(|sid| contains_source_marker(line, sid))
            || tombstone.matches_text_selector(line);

        if line_matches {
            keep[i] = false;
            changed = true;
            // If immediately preceded by a `<!-- mem:... -->` or `<!-- fact:... -->` comment line, remove it if orphaned.
            if i > 0
                && (lines[i - 1].trim().starts_with("<!-- mem:")
                    || lines[i - 1].trim().starts_with("<!-- fact:"))
            {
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

pub(super) fn find_block_end(lines: &[&str], start: usize) -> usize {
    let mut j = start + 1;
    while j < lines.len() {
        let t = lines[j].trim();
        if t.is_empty()
            || t.starts_with("<!-- mem:")
            || t.starts_with("<!-- fact:")
            || t.starts_with('#')
        {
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

pub(super) fn find_delimited_token(haystack: &str, needle: &str) -> bool {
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

pub(super) fn has_substantive_markdown_content(content: &str) -> bool {
    let fm = crate::io::parse_frontmatter(content);
    let body = &content[fm.body_start_offset.min(content.len())..];
    body.lines().any(|line| {
        let t = line.trim();
        !t.is_empty() && !t.starts_with('#')
    })
}

pub(super) fn normalize_ws(s: &str) -> String {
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
        && !crate::parts::same_page_family(path, tp)
        && conflict_target_slug(path) != Some(path_to_slug(tp).as_str())
    {
        return false;
    }
    let body_text = body.unwrap_or("");
    tombstone.matches_item(Some(path), None, None, body_text)
        // An appended note names its id in its own form (JSON, or an `e:` marker) and not as `mem:`.
        || parse_shard_records(body_text, path).iter().any(|record| {
            tombstone.matches_item(
                Some(path),
                Some(&record.id),
                record.source_id.as_deref(),
                &record.text,
            )
        })
}
