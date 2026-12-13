//! Inline unified patches and line counts for Claude file-change items: synthesized from
//! Edit/Write/MultiEdit input or structured results, bounded and redacted.

use super::*;

/// Maximum UTF-8 byte length of a unified `patch` carried inline on a `FileChange` item.
pub const FILE_CHANGE_PATCH_MAX_BYTES: usize = 64 * 1024;

/// Most line pairs [line_counts] compares after the common start and end are set aside.
const LINE_DIFF_MAX_CELLS: usize = 4_000_000;

/// Maximum DP table size for computing an ordered LCS edit script in unified diff hunks.
/// Larger changed middles fall back to a single replacement hunk so huge files never stall CPU.
const UNIFIED_DIFF_LCS_MAX_CELLS: usize = 1_000_000;

/// Number of unchanged context lines kept around each change in unified diff hunks.
const UNIFIED_DIFF_CONTEXT_LINES: usize = 3;

type LineCounts = (Option<u32>, Option<u32>);

enum SynthesizedPatch {
    None,
    Patch(String),
    TooLarge,
}

fn raw_input_str<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let map = input.as_object()?;
    for key in keys {
        if let Some(s) = map.get(*key).and_then(Value::as_str) {
            return Some(s);
        }
    }
    None
}

/// Lines added and removed by an ordered line diff (a longest common subsequence), or None when
/// the changed middle is too large to compare.
fn line_counts(old: &str, new: &str) -> Option<(u32, u32)> {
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

fn quote_diff_path(path: &str) -> String {
    let mut quoted = String::with_capacity(path.len());
    let mut needs = false;
    for c in path.chars() {
        let code = c as u32;
        let escaped = match c {
            '"' | '\\' => format!("\\{c}"),
            '\t' => "\\t".into(),
            '\n' => "\\n".into(),
            '\r' => "\\r".into(),
            _ if code < 0x20 || code == 0x7f => format!("\\{code:03o}"),
            _ => c.to_string(),
        };
        needs |= escaped.len() != c.len_utf8() || !escaped.starts_with(c);
        quoted.push_str(&escaped);
    }
    if needs {
        format!("\"{quoted}\"")
    } else {
        path.to_owned()
    }
}

fn diff_header_path(prefix: &str, path: &str) -> String {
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
fn split_diff_lines(text: &str) -> Vec<(&str, bool)> {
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
fn build_unified_hunks(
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
fn build_unified_diff_section(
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

/// Redacts a unified diff patch through `redact`.
///
/// Within each hunk:
/// 1. Each body line has its 1-byte `+`/`-`/` ` prefix stripped before redaction so rules whose
///    boundary excludes `-` (such as `sk-...` and `eyJ...`) still catch column-0 deleted secrets.
/// 2. The hunk's reconstructed old-side view (` ` + `-` lines) and new-side view (` ` + `+` lines)
///    are each passed through `redact` so multi-line patterns (such as `"api_key":\n"secret"` across
///    context and added/deleted lines, or across consecutive `+`/`-` lines) are redacted too.
/// 3. Header lines and the final assembled patch also pass through `redact`.
pub(crate) fn scrub_unified_patch_with(
    patch: &str,
    mut redact: impl FnMut(&str) -> String,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut hunk_body_indices: Vec<usize> = Vec::new();

    let scrub_hunk_sides =
        |lines: &mut [String], indices: &mut Vec<usize>, redact: &mut dyn FnMut(&str) -> String| {
            if indices.is_empty() {
                return;
            }
            for include_prefix in [b'-', b'+'] {
                let side: Vec<(usize, u8)> = indices
                    .iter()
                    .copied()
                    .filter_map(|idx| {
                        let first = lines[idx].as_bytes().first().copied()?;
                        (first == b' ' || first == include_prefix).then_some((idx, first))
                    })
                    .collect();
                if side.len() < 2 {
                    continue;
                }
                let view = side
                    .iter()
                    .map(|&(idx, _)| &lines[idx][1..])
                    .collect::<Vec<_>>()
                    .join("\n");
                let scrubbed = redact(&view);
                if scrubbed == view {
                    continue;
                }
                let scrubbed_lines: Vec<&str> = scrubbed.split('\n').collect();
                if scrubbed_lines.len() == side.len() {
                    for (&(idx, prefix), new_body) in side.iter().zip(scrubbed_lines) {
                        if &lines[idx][1..] != new_body {
                            let mut rebuilt = String::with_capacity(1 + new_body.len());
                            rebuilt.push(prefix as char);
                            rebuilt.push_str(new_body);
                            lines[idx] = rebuilt;
                        }
                    }
                }
            }
            indices.clear();
        };

    for line in patch.split('\n') {
        let is_header = line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("diff --git ")
            || line.starts_with("@@ ");
        if !is_header
            && let Some(first) = line.as_bytes().first().copied()
            && matches!(first, b'+' | b'-' | b' ')
        {
            let scrubbed = redact(&line[1..]);
            let mut rebuilt = String::with_capacity(1 + scrubbed.len());
            rebuilt.push(first as char);
            rebuilt.push_str(&scrubbed);
            hunk_body_indices.push(lines.len());
            lines.push(rebuilt);
        } else {
            if is_header {
                scrub_hunk_sides(&mut lines, &mut hunk_body_indices, &mut redact);
            }
            lines.push(redact(line));
        }
    }
    scrub_hunk_sides(&mut lines, &mut hunk_body_indices, &mut redact);
    redact(&lines.join("\n"))
}

fn scrub_unified_patch(patch: &str) -> String {
    scrub_unified_patch_with(patch, goat2_secret_redaction::redact_text)
}

/// Scrub a `FileChange` body's inline `patch` through `redact` (for example the session's
/// `ToolRedaction` carrying MCP bearer and instance-specific needles) and re-check
/// [FILE_CHANGE_PATCH_MAX_BYTES].
pub(crate) fn scrub_file_change_patch(body: &mut TurnItemBody, redact: impl FnMut(&str) -> String) {
    if let TurnItemBody::FileChange {
        patch,
        patch_omitted,
        ..
    } = body
        && let Some(text) = patch.take()
    {
        let scrubbed = scrub_unified_patch_with(&text, redact);
        if scrubbed.len() <= FILE_CHANGE_PATCH_MAX_BYTES {
            *patch = Some(scrubbed);
        } else {
            *patch_omitted = Some(true);
        }
    }
}

fn format_structured_patch(path: &str, hunks: &[Value], is_create: bool) -> SynthesizedPatch {
    use std::fmt::Write as _;

    if hunks.is_empty() {
        return SynthesizedPatch::None;
    }
    let a_path = diff_header_path("a/", path);
    let b_path = diff_header_path("b/", path);
    let new_file_header = is_create
        && hunks
            .iter()
            .all(|hunk| hunk.get("oldLines").and_then(Value::as_u64) == Some(0));
    let mut out = if new_file_header {
        format!("diff --git {a_path} {b_path}\nnew file mode 100644\n--- /dev/null\n+++ {b_path}")
    } else {
        format!("diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}")
    };
    let mut hunk_count = 0usize;
    let max_raw = FILE_CHANGE_PATCH_MAX_BYTES * 2;
    for hunk in hunks {
        let Some(lines) = hunk.get("lines").and_then(Value::as_array) else {
            continue;
        };
        let body: Vec<&str> = lines.iter().filter_map(Value::as_str).collect();
        if body.is_empty() {
            continue;
        }
        let old_lines = hunk
            .get("oldLines")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| {
                body.iter()
                    .filter(|l| !l.starts_with('+') && !l.starts_with('\\'))
                    .count() as u64
            });
        let new_lines = hunk
            .get("newLines")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| {
                body.iter()
                    .filter(|l| !l.starts_with('-') && !l.starts_with('\\'))
                    .count() as u64
            });
        let old_start = hunk
            .get("oldStart")
            .and_then(Value::as_u64)
            .unwrap_or(if old_lines == 0 { 0 } else { 1 });
        let new_start = hunk
            .get("newStart")
            .and_then(Value::as_u64)
            .unwrap_or(if new_lines == 0 { 0 } else { 1 });
        let _ = write!(
            out,
            "\n@@ -{old_start},{old_lines} +{new_start},{new_lines} @@"
        );
        for line in body {
            out.push('\n');
            if line.is_empty() {
                out.push(' ');
            } else {
                out.push_str(line);
            }
            if out.len() > max_raw {
                return SynthesizedPatch::TooLarge;
            }
        }
        hunk_count += 1;
    }
    if hunk_count == 0 {
        SynthesizedPatch::None
    } else {
        SynthesizedPatch::Patch(out)
    }
}

fn synthesize_input_file_change(
    normalized_tool: &str,
    diff_path: &str,
    input: &Value,
) -> (SynthesizedPatch, LineCounts) {
    match normalized_tool {
        "edit" => {
            let old = raw_input_str(input, &["old_string", "oldString"]);
            let new = raw_input_str(input, &["new_string", "newString"]);
            if old.is_none() && new.is_none() {
                return (SynthesizedPatch::None, (None, None));
            }
            let old_text = old.unwrap_or("");
            let new_text = new.unwrap_or("");
            if old_text == new_text {
                return (SynthesizedPatch::None, (None, None));
            }
            let counts = match line_counts(old_text, new_text) {
                Some((a, d)) => (Some(a), Some(d)),
                None => (None, None),
            };
            let patch = match build_unified_diff_section(
                diff_path,
                "modify",
                Some(old_text),
                new_text,
                1,
            ) {
                Some(section) => SynthesizedPatch::Patch(section),
                None => SynthesizedPatch::None,
            };
            (patch, counts)
        }
        "multiedit" => {
            let Some(edits) = input.get("edits").and_then(Value::as_array) else {
                return (SynthesizedPatch::None, (None, None));
            };
            let mut file_hunks = Vec::new();
            let mut total_add = 0u32;
            let mut total_del = 0u32;
            let mut counted = true;
            let mut any_changed = false;
            let mut approx_bytes = 0usize;
            let mut too_large = false;
            let max_raw = FILE_CHANGE_PATCH_MAX_BYTES * 2;
            for edit in edits {
                let old = raw_input_str(edit, &["old_string", "oldString"]);
                let new = raw_input_str(edit, &["new_string", "newString"]);
                if old.is_none() && new.is_none() {
                    continue;
                }
                let old_text = old.unwrap_or("");
                let new_text = new.unwrap_or("");
                if old_text == new_text {
                    continue;
                }
                any_changed = true;
                match line_counts(old_text, new_text) {
                    Some((a, d)) => {
                        total_add = total_add.saturating_add(a);
                        total_del = total_del.saturating_add(d);
                    }
                    None => counted = false,
                }
                if !too_large && let Some(hunks) = build_unified_hunks(old_text, new_text, 1, 1) {
                    approx_bytes = approx_bytes.saturating_add(hunks.len() + 1);
                    if approx_bytes > max_raw {
                        too_large = true;
                        file_hunks.clear();
                    } else {
                        file_hunks.push(hunks);
                    }
                }
            }
            if !any_changed {
                return (SynthesizedPatch::None, (None, None));
            }
            let counts = if counted {
                (Some(total_add), Some(total_del))
            } else {
                (None, None)
            };
            let patch = if too_large {
                SynthesizedPatch::TooLarge
            } else if file_hunks.is_empty() {
                SynthesizedPatch::None
            } else {
                let a_path = diff_header_path("a/", diff_path);
                let b_path = diff_header_path("b/", diff_path);
                SynthesizedPatch::Patch(format!(
                    "diff --git {a_path} {b_path}\n--- {a_path}\n+++ {b_path}\n{}",
                    file_hunks.join("\n")
                ))
            };
            (patch, counts)
        }
        "write" => {
            let Some(content) = raw_input_str(input, &["content"]) else {
                return (SynthesizedPatch::None, (None, None));
            };
            let counts = match line_counts("", content) {
                Some((a, d)) => (Some(a), Some(d)),
                None => (None, None),
            };
            let patch = if content.len() > FILE_CHANGE_PATCH_MAX_BYTES * 2 {
                SynthesizedPatch::TooLarge
            } else {
                match build_unified_diff_section(diff_path, "add", None, content, 1) {
                    Some(section) => SynthesizedPatch::Patch(section),
                    None => SynthesizedPatch::None,
                }
            };
            (patch, counts)
        }
        _ => (SynthesizedPatch::None, (None, None)),
    }
}

fn finalize_patch(raw_patch: SynthesizedPatch) -> (Option<String>, Option<bool>) {
    match raw_patch {
        SynthesizedPatch::None => (None, None),
        SynthesizedPatch::TooLarge => (None, Some(true)),
        SynthesizedPatch::Patch(raw) => {
            if raw.len() > FILE_CHANGE_PATCH_MAX_BYTES * 2 {
                return (None, Some(true));
            }
            let redacted = scrub_unified_patch(&raw);
            if redacted.len() <= FILE_CHANGE_PATCH_MAX_BYTES {
                (Some(redacted), None)
            } else {
                (None, Some(true))
            }
        }
    }
}

pub(super) fn file_change_patch_and_counts(
    normalized_tool: &str,
    diff_path: &str,
    input: &Value,
    structured: Option<&Value>,
    is_error: bool,
) -> (Option<String>, Option<bool>, LineCounts) {
    // Claude 2.1.346+ marks non-text files with `notText`: never synthesize a text diff or bogus
    // line counts for binary/non-text file results.
    if super::read_not_text_reason(structured).is_some() {
        return (None, None, (None, None));
    }
    let staged = structured
        .and_then(|result| result.get("staged"))
        .and_then(Value::as_bool)
        == Some(true);
    let structured_counts = structured.map(patch_line_counts).unwrap_or((None, None));
    if staged {
        return (None, None, structured_counts);
    }
    let structured_patch = if let Some(result) = structured {
        let is_create = result.get("type").and_then(Value::as_str) == Some("create");
        let from_hunks = result
            .get("structuredPatch")
            .and_then(Value::as_array)
            .filter(|hunks| !hunks.is_empty())
            .map(|hunks| format_structured_patch(diff_path, hunks, is_create))
            .unwrap_or(SynthesizedPatch::None);
        if !matches!(from_hunks, SynthesizedPatch::None) {
            from_hunks
        } else if is_create && let Some(content) = result.get("content").and_then(Value::as_str) {
            if content.len() > FILE_CHANGE_PATCH_MAX_BYTES * 2 {
                SynthesizedPatch::TooLarge
            } else {
                match build_unified_diff_section(diff_path, "add", None, content, 1) {
                    Some(section) => SynthesizedPatch::Patch(section),
                    None => SynthesizedPatch::None,
                }
            }
        } else {
            SynthesizedPatch::None
        }
    } else {
        SynthesizedPatch::None
    };

    let (raw_patch, counts) = if !matches!(structured_patch, SynthesizedPatch::None) {
        (structured_patch, structured_counts)
    } else if is_error {
        // v1 ClaudeAdapterV2.ts:3533: do not synthesize an unapplied diff from tool input when
        // the file change failed, was denied, or was interrupted.
        (SynthesizedPatch::None, structured_counts)
    } else {
        let (input_patch, input_counts) =
            synthesize_input_file_change(normalized_tool, diff_path, input);
        let counts = if structured_counts.0.is_some() || structured_counts.1.is_some() {
            structured_counts
        } else {
            input_counts
        };
        (input_patch, counts)
    };

    let (patch, patch_omitted) = finalize_patch(raw_patch);
    (patch, patch_omitted, counts)
}

/// v1 `claudeFileChangeLineCounts`: `+`/`-` lines in the structured patch.
fn patch_line_counts(result: &Value) -> (Option<u32>, Option<u32>) {
    if let Some(hunks) = result
        .get("structuredPatch")
        .and_then(Value::as_array)
        .filter(|hunks| !hunks.is_empty())
    {
        let mut saw_lines = false;
        let (mut added, mut removed) = (0u32, 0u32);
        for lines in hunks
            .iter()
            .filter_map(|hunk| hunk.get("lines").and_then(Value::as_array))
        {
            saw_lines = true;
            for line in lines.iter().filter_map(Value::as_str) {
                if line.starts_with('+') {
                    added = added.saturating_add(1);
                } else if line.starts_with('-') {
                    removed = removed.saturating_add(1);
                }
            }
        }
        if saw_lines {
            return (Some(added), Some(removed));
        }
    }
    if result.get("type").and_then(Value::as_str) == Some("create")
        && let Some(content) = result.get("content").and_then(Value::as_str)
    {
        return (Some(content.lines().count() as u32), Some(0));
    }
    (None, None)
}

/// Extract Claude `2.1.346+` `notText` reason from a structured `tool_use_result` (top-level
/// `notText` / `not_text` or nested `file.notText` / `file.not_text`). Accepts non-empty strings,
/// `true` (normalized to `"non-text file"`), or structured objects carrying `reason` / `message` /
/// `kind` / `mimeType` / `mime_type`.
pub fn read_not_text_reason(structured: Option<&Value>) -> Option<String> {
    let extract = |val: &Value| -> Option<String> {
        match val {
            Value::String(s) => {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
            Value::Bool(true) => Some("non-text file".to_owned()),
            Value::Object(map) => {
                for key in ["reason", "message", "kind", "mimeType", "mime_type"] {
                    if let Some(s) = map
                        .get(key)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        return Some(s.to_owned());
                    }
                }
                (!map.is_empty()).then(|| "non-text file".to_owned())
            }
            _ => None,
        }
    };
    let root = structured?.as_object()?;
    for object in [
        Some(root),
        root.get("file").and_then(Value::as_object),
        root.get("details").and_then(Value::as_object),
    ]
    .into_iter()
    .flatten()
    {
        for key in ["non_text_reason", "nonTextReason", "notText", "not_text"] {
            if let Some(reason) = object.get(key).and_then(extract) {
                return Some(reason);
            }
        }
    }
    None
}

#[test]
fn read_accepts_structured_non_text_reason() {
    let value = serde_json::json!({"file":{"non_text_reason":"binary_file"}});
    assert_eq!(
        read_not_text_reason(Some(&value)).as_deref(),
        Some("binary_file")
    );
}
