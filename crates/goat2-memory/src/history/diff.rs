use super::*;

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

pub(super) fn strip_updated_churn_lines(content: &str) -> Vec<&str> {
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

pub(super) fn heading_sets_history(line: &str) -> Option<bool> {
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

pub(super) fn is_substantive_fact_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t == "---" || t.starts_with('#') {
        return false;
    }
    if t.starts_with("<!--") && t.ends_with("-->") {
        return t.contains("superseded:");
    }
    true
}

pub(super) fn normalize_fact_line(line: &str) -> String {
    line.trim()
        .trim_start_matches('-')
        .trim_start_matches('*')
        .trim()
        .to_lowercase()
}

pub(super) fn serialize_records(entries: &[StoredHistoryRecord]) -> String {
    let mut out = String::new();
    for entry in entries {
        if let Ok(line) = serde_json::to_string(entry) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}
