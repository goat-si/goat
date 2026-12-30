use super::quote_diff_path;

/// Maximum UTF-8 byte length of a unified `patch` carried inline on a `FileChange` item.
pub const FILE_CHANGE_PATCH_MAX_BYTES: usize = 64 * 1024;

/// Most line pairs [line_counts] compares after the common start and end are set aside.
const LINE_DIFF_MAX_CELLS: usize = 4_000_000;

/// Maximum DP table size for computing an ordered LCS edit script in unified diff hunks.
/// Larger changed middles fall back to a single replacement hunk so huge files never stall CPU.
const UNIFIED_DIFF_LCS_MAX_CELLS: usize = 1_000_000;

/// Number of unchanged context lines kept around each change in unified diff hunks.
const UNIFIED_DIFF_CONTEXT_LINES: usize = 3;

/// Lines added and removed by an ordered line diff (a longest common subsequence), or None when
/// the changed middle is too large to compare.
pub fn line_counts(old: &str, new: &str) -> Option<(u32, u32)> {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[prefix..], &new[prefix..]);
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&old[..old.len() - suffix], &new[..new.len() - suffix]);
    if old.len().saturating_mul(new.len()) > LINE_DIFF_MAX_CELLS {
        return None;
    }
    let mut row = vec![0u32; new.len() + 1];
    for a in old {
        let mut diagonal = 0;
        for (j, b) in new.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if a == b {
                diagonal + 1
            } else {
                above.max(row[j])
            };
            diagonal = above;
        }
    }
    let common = row[new.len()] as usize;
    Some(((new.len() - common) as u32, (old.len() - common) as u32))
}

pub fn diff_header_path(prefix: &str, path: &str) -> String {
    let normalized = path.trim_start_matches('/');
    let normalized = if normalized.is_empty() {
        "file"
    } else {
        normalized
    };
    quote_diff_path(&format!("{prefix}{normalized}"))
}

/// Split `text` into `(line, has_trailing_newline)` pairs, preserving whether the final line
/// ended with `\n`.
pub fn split_diff_lines(text: &str) -> Vec<(&str, bool)> {
    if text.is_empty() {
        return Vec::new();
    }
    let trailing_nl = text.ends_with('\n');
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut lines: Vec<(&str, bool)> = body.split('\n').map(|line| (line, true)).collect();
    if !trailing_nl && let Some(last) = lines.last_mut() {
        last.1 = false;
    }
    lines
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp<'a> {
    Equal(&'a str, bool),
    Delete(&'a str, bool),
    Insert(&'a str, bool),
}

/// Build unified diff hunks (`@@ -<old> +<new> @@\n...`) between `old` and `new`, applying a
/// 1-based `old_start_offset` / `new_start_offset` for snippet edits (`1, 1` for full-file diffs).
pub fn build_unified_hunks(
    old: &str,
    new: &str,
    old_start_offset: usize,
    new_start_offset: usize,
) -> Option<String> {
    if old == new {
        return None;
    }
    let old_lines = split_diff_lines(old);
    let new_lines = split_diff_lines(new);
    let prefix = old_lines
        .iter()
        .zip(&new_lines)
        .take_while(|(a, b)| a == b)
        .count();
    let rem_old = &old_lines[prefix..];
    let rem_new = &new_lines[prefix..];
    let suffix = rem_old
        .iter()
        .rev()
        .zip(rem_new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mid_old = &rem_old[..rem_old.len() - suffix];
    let mid_new = &rem_new[..rem_new.len() - suffix];
    if mid_old.is_empty() && mid_new.is_empty() {
        return None;
    }

    let mut ops: Vec<DiffOp<'_>> =
        Vec::with_capacity(old_lines.len().saturating_add(new_lines.len()));
    for &(line, has_nl) in &old_lines[..prefix] {
        ops.push(DiffOp::Equal(line, has_nl));
    }

    if mid_old.len().saturating_mul(mid_new.len()) <= UNIFIED_DIFF_LCS_MAX_CELLS {
        let m = mid_old.len();
        let n = mid_new.len();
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
        let (mut i, mut j) = (0usize, 0usize);
        while i < m && j < n {
            if mid_old[i] == mid_new[j] {
                ops.push(DiffOp::Equal(mid_old[i].0, mid_old[i].1));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(DiffOp::Delete(mid_old[i].0, mid_old[i].1));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(mid_new[j].0, mid_new[j].1));
                j += 1;
            }
        }
        while i < m {
            ops.push(DiffOp::Delete(mid_old[i].0, mid_old[i].1));
            i += 1;
        }
        while j < n {
            ops.push(DiffOp::Insert(mid_new[j].0, mid_new[j].1));
            j += 1;
        }
    } else {
        for &(line, has_nl) in mid_old {
            ops.push(DiffOp::Delete(line, has_nl));
        }
        for &(line, has_nl) in mid_new {
            ops.push(DiffOp::Insert(line, has_nl));
        }
    }

    for &(line, has_nl) in &old_lines[old_lines.len() - suffix..] {
        ops.push(DiffOp::Equal(line, has_nl));
    }

    let mut old_pos = Vec::with_capacity(ops.len() + 1);
    let mut new_pos = Vec::with_capacity(ops.len() + 1);
    let (mut oi, mut ni) = (0usize, 0usize);
    for op in &ops {
        old_pos.push(oi);
        new_pos.push(ni);
        match op {
            DiffOp::Equal(_, _) => {
                oi += 1;
                ni += 1;
            }
            DiffOp::Delete(_, _) => oi += 1,
            DiffOp::Insert(_, _) => ni += 1,
        }
    }
    old_pos.push(oi);
    new_pos.push(ni);

    let mut hunk_ranges: Vec<(usize, usize)> = Vec::new();
    let mut k = 0usize;
    while k < ops.len() {
        if matches!(ops[k], DiffOp::Equal(_, _)) {
            k += 1;
            continue;
        }
        let change_start = k;
        while k < ops.len() && !matches!(ops[k], DiffOp::Equal(_, _)) {
            k += 1;
        }
        let change_end = k;
        let hunk_start = change_start.saturating_sub(UNIFIED_DIFF_CONTEXT_LINES);
        let hunk_end = (change_end + UNIFIED_DIFF_CONTEXT_LINES).min(ops.len());
        if let Some(last) = hunk_ranges.last_mut()
            && hunk_start <= last.1
        {
            last.1 = hunk_end;
        } else {
            hunk_ranges.push((hunk_start, hunk_end));
        }
    }
    if hunk_ranges.is_empty() {
        return None;
    }

    let old_base = old_start_offset.max(1);
    let new_base = new_start_offset.max(1);
    let mut out_lines: Vec<String> = Vec::new();
    for (hunk_start, hunk_end) in hunk_ranges {
        let old_count = old_pos[hunk_end] - old_pos[hunk_start];
        let new_count = new_pos[hunk_end] - new_pos[hunk_start];
        let old_start = if old_count == 0 {
            old_pos[hunk_start] + old_base - 1
        } else {
            old_pos[hunk_start] + old_base
        };
        let new_start = if new_count == 0 {
            new_pos[hunk_start] + new_base - 1
        } else {
            new_pos[hunk_start] + new_base
        };
        out_lines.push(format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@"
        ));
        for &op in &ops[hunk_start..hunk_end] {
            match op {
                DiffOp::Equal(line, has_nl) => {
                    out_lines.push(format!(" {line}"));
                    if !has_nl {
                        out_lines.push("\\ No newline at end of file".to_owned());
                    }
                }
                DiffOp::Delete(line, has_nl) => {
                    out_lines.push(format!("-{line}"));
                    if !has_nl {
                        out_lines.push("\\ No newline at end of file".to_owned());
                    }
                }
                DiffOp::Insert(line, has_nl) => {
                    out_lines.push(format!("+{line}"));
                    if !has_nl {
                        out_lines.push("\\ No newline at end of file".to_owned());
                    }
                }
            }
        }
    }
    Some(out_lines.join("\n"))
}

/// Build a single git-style unified diff section (`diff --git a/<p> b/<p>\n...`).
pub fn build_unified_diff_section(
    path: &str,
    operation: &str,
    old: Option<&str>,
    new: &str,
    start_line_offset: usize,
) -> Option<String> {
    let a_path = diff_header_path("a/", path);
    let b_path = diff_header_path("b/", path);
    if operation == "add" || old.is_none() {
        let new_lines = split_diff_lines(new);
        let mut lines = vec![
            format!("diff --git {a_path} {b_path}"),
            "new file mode 100644".to_owned(),
            "--- /dev/null".to_owned(),
            format!("+++ {b_path}"),
        ];
        if !new_lines.is_empty() {
            lines.push(format!("@@ -0,0 +1,{} @@", new_lines.len()));
            for (line, has_nl) in new_lines {
                lines.push(format!("+{line}"));
                if !has_nl {
                    lines.push("\\ No newline at end of file".to_owned());
                }
            }
        }
        return Some(lines.join("\n"));
    }
    let old_text = old.unwrap_or("");
    if operation == "delete" && new.is_empty() {
        let old_lines = split_diff_lines(old_text);
        let mut lines = vec![
            format!("diff --git {a_path} {b_path}"),
            "deleted file mode 100644".to_owned(),
            format!("--- {a_path}"),
            "+++ /dev/null".to_owned(),
        ];
        if !old_lines.is_empty() {
            lines.push(format!("@@ -1,{} +0,0 @@", old_lines.len()));
            for (line, has_nl) in old_lines {
                lines.push(format!("-{line}"));
                if !has_nl {
                    lines.push("\\ No newline at end of file".to_owned());
                }
            }
        }
        return Some(lines.join("\n"));
    }
    let hunks = build_unified_hunks(old_text, new, start_line_offset, start_line_offset)?;
    Some(format!(
        "diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}\n{hunks}"
    ))
}

#[test]
fn edit_preserves_snippet_offsets_and_final_newline_change() {
    let patch = build_unified_diff_section("a.txt", "edit", Some("a"), "a\n", 7);
    assert_eq!(
        patch.as_deref(),
        Some(
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -7,1 +7,1 @@\n-a\n\\ No newline at end of file\n+a"
        )
    );
}
