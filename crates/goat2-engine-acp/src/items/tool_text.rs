use serde_json::Value;

use super::ToolState;
use crate::wire::text_field;

/// v1 `extractToolCallCommand`: `rawInput.command` (string or argv) or `cmd`.
pub fn tool_command(state: &ToolState) -> Option<String> {
    let input = state.raw_input.as_ref()?;
    for key in ["command", "cmd"] {
        match input.get(key) {
            Some(Value::String(s)) if !s.trim().is_empty() => return Some(s.trim().to_owned()),
            Some(Value::Array(parts)) if !parts.is_empty() => {
                let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
                if !parts.is_empty() {
                    return Some(parts.join(" "));
                }
            }
            _ => {}
        }
    }
    None
}

/// v1 `commandExitCode` (toolProjection.ts:24-33), plus `metadata.exit` fallback for custom
/// ACP agents that nest the process exit status under `rawOutput.metadata`.
pub fn command_exit_code(raw_output: Option<&Value>) -> Option<i32> {
    let record = raw_output?.as_object()?;
    for key in ["exitCode", "exit_code", "code"] {
        if let Some(code) = record.get(key).and_then(Value::as_i64) {
            return i32::try_from(code).ok();
        }
    }
    if let Some(meta) = record.get("metadata").and_then(Value::as_object) {
        for key in ["exit", "exitCode", "exit_code", "code"] {
            if let Some(code) = meta.get(key).and_then(Value::as_i64) {
                return i32::try_from(code).ok();
            }
        }
    }
    None
}

/// v1 `resolvedPathInfo` (toolProjection.ts:48-74).
pub fn tool_path(state: &ToolState) -> Option<String> {
    if let Some(Value::Array(locations)) = &state.locations {
        for location in locations {
            if let Some(path) = text_field(location, "path") {
                return Some(path);
            }
        }
    }
    let input = state.raw_input.as_ref()?;
    for key in ["path", "filePath", "file_path", "url", "query", "pattern"] {
        if let Some(path) = text_field(input, key) {
            return Some(path);
        }
    }
    None
}

/// Text of tool output content blocks (v1 `toolCallContentText`).
pub fn tool_output_text(state: &ToolState) -> Option<String> {
    let mut out = String::new();
    if let Some(Value::Array(content)) = &state.content {
        for entry in content {
            if entry.get("type").and_then(Value::as_str) == Some("content")
                && let Some(text) = entry
                    .get("content")
                    .and_then(|c| c.get("text"))
                    .and_then(Value::as_str)
            {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(text);
            }
        }
    }
    if out.is_empty() {
        match &state.raw_output {
            Some(Value::String(s)) => out.push_str(s),
            Some(value) => {
                for key in ["output", "stdout", "formatted_output", "aggregated_output"] {
                    if let Some(text) = value.get(key).and_then(Value::as_str) {
                        out.push_str(text);
                        break;
                    }
                }
            }
            None => {}
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

/// The largest final output of a tool an item carries (owner and lane E 2026-12-01, P2-B): up to
/// it the output passes whole and uncut, a command's and a dynamic (MCP or other non-command)
/// tool's alike, and the store makes the one cut (a command's end, a tool's start; v1
/// CommandOutputHub.ts persistedCommandOutput :85-101 and WireProjection.ts truncateDetail
/// @916b5ccc1b2); over it nothing is kept (`output` None, `outputOmitted: true`), never a cut.
/// Counted after redaction, which reads the whole text: a command's output in UTF-8 bytes, a
/// dynamic tool's value by the bytes of its strings and keys ([value_text_within], the store's
/// definition).
pub use goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES;

/// v1 textFromUnknown (toolOutputText.ts:17-63 @916b5ccc1b2): the text of a `rawOutput` of any
/// shape (string, byte array, list, or the first text-bearing key of a record).
pub(crate) fn text_from_unknown(value: &Value) -> Option<String> {
    fn bytes(value: &Value) -> Option<String> {
        let list = value.as_array().filter(|l| !l.is_empty())?;
        let bytes: Option<Vec<u8>> = list
            .iter()
            .map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
            .collect();
        String::from_utf8(bytes?).ok().filter(|t| !t.is_empty())
    }
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(list) => bytes(value).or_else(|| {
            let parts: Vec<String> = list
                .iter()
                .filter_map(text_from_unknown)
                .filter(|t| !t.is_empty())
                .collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }),
        Value::Object(record) => {
            for key in [
                "output_for_prompt",
                "stdout",
                "stderr",
                "output",
                "combinedOutput",
                "combined_output",
                "content",
                "text",
                "message",
            ] {
                if let Some(text) = record
                    .get(key)
                    .and_then(text_from_unknown)
                    .filter(|t| !t.is_empty())
                {
                    return Some(text);
                }
            }
            record
                .get("Result")
                .filter(|r| r.is_object())
                .or_else(|| record.get("result").filter(|r| r.is_object()))
                .and_then(text_from_unknown)
        }
        _ => None,
    }
}

/// The final output text of a command or non-MCP tool: v1 persisted `rawOutput ?? content`
/// through textFromUnknown (adapter.ts:2697-2701 @916b5ccc1b2), and kept background output in
/// `rawOutput` (toolOutputText.ts:113-131); GOAT 2 puts that output into `content`
/// ([ToolState::output_put]), so then the content comes first. A `rawOutput` without text (an
/// exit code alone) falls back to the content.
pub fn final_output_text(state: &ToolState) -> Option<String> {
    let raw = || {
        state
            .raw_output
            .as_ref()
            .and_then(text_from_unknown)
            .filter(|t| !t.trim().is_empty())
    };
    if state.output_put {
        tool_output_text(state).or_else(raw)
    } else {
        raw().or_else(|| tool_output_text(state))
    }
}

/// Whether a value's strings and keys hold at most `left` bytes (`left` keeps what is left):
/// the store's count for a dynamic tool's output, restated (goat2-thread-store src/blob.rs
/// `text_within` @f523012c5ed, private to that crate). Numbers, literals and JSON punctuation do
/// not count; a value of exactly `left` bytes fits.
pub fn value_text_within(value: &Value, left: &mut usize) -> bool {
    fn take(left: &mut usize, n: usize) -> bool {
        match left.checked_sub(n) {
            Some(rest) => {
                *left = rest;
                true
            }
            None => false,
        }
    }
    match value {
        Value::String(s) => take(left, s.len()),
        Value::Array(items) => items.iter().all(|item| value_text_within(item, left)),
        Value::Object(map) => map
            .iter()
            .all(|(key, v)| take(left, key.len()) && value_text_within(v, left)),
        _ => true,
    }
}
