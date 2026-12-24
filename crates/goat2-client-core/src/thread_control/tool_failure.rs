// Parity-Pair: packages/goat2-client/src/work-log/goatToolSummary.ts
// Parity-Pair: packages/goat2-client/runtime/shared/toolOutput.ts
// Parity-Pair: packages/goat2-client/runtime/shared/goatMcpToolPresentationBase.ts
//! Whether a finished tool call failed, although its provider reported it as completed
//! (packages/client-runtime/src/work-log/presentation.ts, packages/shared/src/toolOutput.ts,
//! packages/goat2-client/src/work-log/goatToolSummary.ts).

use serde_json::{Map, Value};

use super::resend_fold_types::json_str_trimmed;

/// Output beyond this many UTF-16 units is not scanned.
const SCANNED_OUTPUT_UTF16: usize = 32_768;
const MAX_RESULT_DEPTH: u8 = 4;
const TOOL_OUTPUT_FRAME: &str = "<untrusted_tool_output_";

/// Whether completed tool output reads as a failure.
pub fn output_text_indicates_failure(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let has = |needle: &str| text.contains(needle);
    [
        "file not found",
        "no files found",
        "enoent",
        "no such file",
        "commandnotfoundexception",
        "command not found",
        "is not recognized as the name of a cmdlet",
        "a parameter cannot be found that matches parameter name",
    ]
    .into_iter()
    .any(has)
        || (has("cannot find path") && has("because it does not exist"))
        || (has("is not recognized") && has("the term '"))
        || names_nonzero_exit_code(&text)
}

/// "exit code 2", "exit code: 2" and "exited with exit code 2".
fn names_nonzero_exit_code(lower: &str) -> bool {
    lower.match_indices("exit code").any(|(at, phrase)| {
        let after = &lower[at + phrase.len()..];
        let rest = after.trim_start();
        let colon = rest.strip_prefix(':');
        if colon.is_none() && rest.len() == after.len() {
            return false;
        }
        let number = colon.map_or(rest, str::trim_start);
        let digits = number.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || number.starts_with('0') {
            return false;
        }
        let ends_word =
            !number[digits..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let before = &lower[..at];
        ends_word
            || (colon.is_none()
                && (before.ends_with("exit with ") || before.ends_with("exited with ")))
    })
}

/// The start of an output, at most [SCANNED_OUTPUT_UTF16] units of JavaScript's string length.
fn scanned_output(output: &str) -> &str {
    if output.len() <= SCANNED_OUTPUT_UTF16 {
        return output;
    }
    let mut units = 0;
    for (at, c) in output.char_indices() {
        units += c.len_utf16();
        if units > SCANNED_OUTPUT_UTF16 {
            return &output[..at];
        }
    }
    output
}

/// Whether a turn item failed. item is the item object of a log line or a live frame.
pub(crate) fn item_indicates_failure(item: &Map<String, Value>, kind: &str, status: &str) -> bool {
    if matches!(status, "failed" | "declined") {
        return true;
    }
    match kind {
        "command_execution" => command_failed(item),
        "dynamic_tool" => {
            let name = json_str_trimmed(item, "toolName").unwrap_or_default();
            let output = item.get("output").or_else(|| {
                item.get("outputMeta")
                    .filter(|_| flag(item, "outputOmitted"))
            });
            is_goat_tool(&name) && output.is_some_and(|output| result_failed(output, 0))
        }
        "screen_cell" => json_str_trimmed(item, "cellStatus").is_some_and(|cell| {
            matches!(cell.as_str(), "failed" | "deadline" | "resource_exhausted")
        }),
        // The row's detail line is the pattern, and the other clients scan that line.
        "file_search" => json_str_trimmed(item, "pattern")
            .is_some_and(|pattern| output_text_indicates_failure(&pattern)),
        "web_search" => item
            .get("patterns")
            .and_then(Value::as_array)
            .is_some_and(|patterns| {
                let patterns: Vec<&str> = patterns.iter().filter_map(Value::as_str).collect();
                output_text_indicates_failure(&patterns.join(", "))
            }),
        _ => false,
    }
}

fn command_failed(item: &Map<String, Value>) -> bool {
    // The exit code outranks text in the output.
    if let Some(code) = item.get("exitCode").and_then(Value::as_i64) {
        return code != 0;
    }
    flag(item, "outputIndicatesFailure")
        || item
            .get("output")
            .and_then(Value::as_str)
            .is_some_and(|output| output_text_indicates_failure(scanned_output(output)))
}

fn flag(item: &Map<String, Value>, key: &str) -> bool {
    item.get(key).and_then(Value::as_bool) == Some(true)
}

/// Whether a GOAT tool's result carries an error: MCP reports one as data of a completed call.
fn result_failed(value: &Value, depth: u8) -> bool {
    if depth > MAX_RESULT_DEPTH {
        return false;
    }
    match value {
        Value::String(text) => serde_json::from_str::<Value>(unframed(text).unwrap_or(text))
            .is_ok_and(|parsed| result_failed(&parsed, depth + 1)),
        Value::Array(blocks) => blocks.iter().any(|block| {
            let text = block
                .get("text")
                .or_else(|| block.get("content").and_then(|content| content.get("text")));
            text.is_some_and(|text| result_failed(text.get("text").unwrap_or(text), depth + 1))
        }),
        Value::Object(record) => {
            flag(record, "isError")
                || flag(record, "is_error")
                || record
                    .get("_tag")
                    .and_then(Value::as_str)
                    .is_some_and(|tag| tag.ends_with("Error") || tag.ends_with("Failure"))
                || record.get("error").is_some_and(|error| !error.is_null())
                || record
                    .get("structuredContent")
                    .filter(|content| !content.is_null())
                    .or_else(|| record.get("content"))
                    .is_some_and(|content| result_failed(content, depth + 1))
        }
        _ => false,
    }
}

/// The text inside the frame the host puts around tool output for the model.
fn unframed(text: &str) -> Option<&str> {
    let (header, body) = text.split_once('\n')?;
    let id = header
        .strip_prefix(TOOL_OUTPUT_FRAME)?
        .split_once(" tool=\"")?
        .0;
    let body = body
        .strip_suffix(&format!("</untrusted_tool_output_{id}>"))?
        .strip_suffix('\n')?;
    if body.starts_with("[SECURITY NOTICE:") {
        return body.split_once('\n').map(|(_, rest)| rest);
    }
    Some(body)
}

/// GOAT tools an engine may name without a server or a goat_ prefix
/// (packages/shared/src/goatMcpToolPresentationBase.ts). Names under t3_ are matched by prefix.
const UNPREFIXED_GOAT_TOOLS: &[&str] = &[
    "channel_bot_home",
    "channel_bot_home_claim",
    "channel_ingest",
    "channel_input_get",
    "channel_task_answer",
    "channel_task_export",
    "channel_task_follow_up",
    "channel_task_get",
    "channel_task_list",
    "channel_task_move",
    "channel_task_report",
    "channel_task_stop",
    "code.run",
    "create_threads",
    "delegate_task",
    "delete_scheduled_task",
    "device_close",
    "device_list",
    "device_open",
    "device_screenshot",
    "html_preview",
    "html_render",
    "link_pull_request",
    "list_scheduled_tasks",
    "list_thread_pull_requests",
    "orchestrator_capabilities",
    "preview_back",
    "preview_click",
    "preview_dialog",
    "preview_drag",
    "preview_evaluate",
    "preview_forward",
    "preview_hover",
    "preview_logs",
    "preview_navigate",
    "preview_open",
    "preview_press",
    "preview_recording_start",
    "preview_recording_stop",
    "preview_reload",
    "preview_resize",
    "preview_scroll",
    "preview_select",
    "preview_set_appearance",
    "preview_snapshot",
    "preview_status",
    "preview_type",
    "preview_upload",
    "preview_wait_for",
    "read_pull_request_guide",
    "request_secret",
    "run_scheduled_task_now",
    "schedule_task",
    "task_cancel",
    "task_status",
    "unlink_pull_request",
    "unwatch_pull_request",
    "update_scheduled_task",
    "watch_pull_request",
    "write_pull_request_guides",
];

const GOAT_SERVERS: [&str; 7] = [
    "goat-direct",
    "goat_direct",
    "goatdirect",
    "goat",
    "t3-code",
    "t3_code",
    "t3code",
];

fn is_goat_tool_id(name: &str) -> bool {
    name.starts_with("goat_") || name.starts_with("t3_") || UNPREFIXED_GOAT_TOOLS.contains(&name)
}

/// Whether a tool name, in any engine's spelling, is one of GOAT's own tools.
pub(crate) fn is_goat_tool(name: &str) -> bool {
    let mut label = name.trim();
    for verb in ["Run ", "Running ", "Ran "] {
        if let Some(call) = label
            .strip_prefix(verb)
            .filter(|call| call.starts_with("mcp_"))
        {
            label = call.trim_end_matches('?');
        }
    }
    let label = label.to_ascii_lowercase();
    if is_goat_tool_id(&label) {
        return true;
    }
    if let Some((server, _)) = label
        .strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
    {
        return GOAT_SERVERS.contains(&server);
    }
    let bare = ["mcp_", "mcp-"]
        .into_iter()
        .find_map(|prefix| label.strip_prefix(prefix))
        .unwrap_or(&label);
    for server in GOAT_SERVERS {
        let Some(rest) = bare.strip_prefix(server) else {
            continue;
        };
        if rest.trim_start().starts_with(['.', ':', '/', '·']) {
            return true;
        }
        if is_goat_tool_id(rest.trim_start_matches(['_', '-', ' '])) {
            return true;
        }
    }
    // OpenCode names the server after the thread: goat-<thread>_<tool>.
    (bare.starts_with("goat-") || bare.starts_with("t3-code-"))
        && bare
            .match_indices('_')
            .any(|(at, _)| is_goat_tool_id(&bare[at + 1..]))
}
