pub use goat2_engine_api::tool_redaction::unified_diff::FILE_CHANGE_PATCH_MAX_BYTES;
pub(crate) use goat2_engine_api::tool_redaction::unified_diff::build_unified_hunks;
pub(super) use goat2_engine_api::tool_redaction::unified_diff::{
    build_unified_diff_section, diff_header_path, line_counts, split_diff_lines,
};
use serde_json::Value;

/// The hunks of a diff entry's ACP V2 `patch: {format: "git_patch", text}` when the text is
/// bare unified hunks (starts at an `@@ -` header); anything else is not read as a patch.
pub(super) fn git_patch_hunks(entry: &Value) -> Option<&str> {
    let patch = entry.get("patch")?;
    if patch.get("format").and_then(Value::as_str) != Some("git_patch") {
        return None;
    }
    patch
        .get("text")
        .and_then(Value::as_str)
        .filter(|text| text.starts_with("@@ -"))
}

/// Lines added and removed by bare unified hunks (no file headers, so a `---` row is a removed
/// line).
pub(super) fn hunk_line_counts(hunks: &str) -> (u32, u32) {
    let (mut added, mut removed) = (0u32, 0u32);
    for line in hunks.split('\n') {
        match line.as_bytes().first() {
            Some(b'+') => added = added.saturating_add(1),
            Some(b'-') => removed = removed.saturating_add(1),
            _ => {}
        }
    }
    (added, removed)
}

/// v1 #4041 `AntigravityEditLocation.ts` CANONICAL_ALIAS_ORDER, then the other agents' names:
/// the first present (non-null) string wins, so PascalCase beats its short and snake aliases.
pub(super) const EDIT_OLD_KEYS: &[&str] = &[
    "TargetContent",
    "Target",
    "target_content",
    "target",
    "old_string",
    "oldString",
    "old_text",
    "oldText",
];
pub(super) const EDIT_NEW_KEYS: &[&str] = &[
    "ReplacementContent",
    "Replacement",
    "replacement_content",
    "replacement",
    "new_string",
    "newString",
    "new_text",
    "newText",
];

pub(super) fn raw_input_str<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let map = input.as_object()?;
    for key in keys {
        if let Some(s) = map.get(*key).and_then(Value::as_str) {
            return Some(s);
        }
    }
    None
}

pub(super) fn raw_input_start_line(value: &Value) -> usize {
    ["StartLine", "start_line", "startLine"]
        .iter()
        .find_map(|key| value.get(*key).and_then(Value::as_u64))
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n >= 1)
        .unwrap_or(1)
}
