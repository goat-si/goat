//! Inline unified patches and line counts for Claude file-change items: synthesized from
//! Edit/Write/MultiEdit input or structured results, bounded and redacted.

use super::*;
pub(crate) use goat2_engine_api::tool_redaction::scrub_unified_patch_with;
pub use goat2_engine_api::tool_redaction::unified_diff::FILE_CHANGE_PATCH_MAX_BYTES;
use goat2_engine_api::tool_redaction::unified_diff::{
    build_unified_diff_section, build_unified_hunks, diff_header_path, line_counts,
};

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
