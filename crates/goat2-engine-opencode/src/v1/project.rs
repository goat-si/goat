//! OpenCode 1.x tool parts as TurnItems.
//!
//! Port of `apps/engine-helper/src/engines/opencode/project.ts` (adapted there from v1
//! `packages/provider-opencode/src/server/toolItems.ts`).

use std::sync::OnceLock;

use goat2_contracts::{IsoDateTime, SubagentActivity, SubagentStep, SubagentStepKind};
use goat2_engine_api::SubagentDetail;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::{
    common::{
        items::{
            ItemBase, TOOL_OUTPUT_READ_MAX_BYTES, item, tool_output_fields, tool_value_fields,
        },
        tool_images::{bounded_image_blocks, with_tool_images},
    },
    seam::utf16_prefix,
    sink::iso_from_ms,
};

/// The driver slug every OpenCode item carries in `nativeItemRef.driver`.
pub(super) const DRIVER: &str = "opencode";

/// The longest web result kept on its item, in UTF-16 units (OpenCode 2 keeps the same).
const SNIPPET_MAX: usize = 8000;

fn state(part: &Value) -> &Value {
    part.get("state").unwrap_or(&Value::Null)
}

fn status(part: &Value) -> &str {
    state(part)
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// Port of `project.ts:8-12` (`toolOutput`): a completed tool's output, a failed tool's error text.
fn tool_output(part: &Value) -> Option<&str> {
    let key = match status(part) {
        "completed" => "output",
        "error" => "error",
        _ => return None,
    };
    state(part)
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// Port of `project.ts:19-27` (`attachmentImages`): base64 data-URL attachments of a completed tool,
/// within the room the text output leaves under the output bound (64 KiB kept for the block
/// wrappers). A path or remote URL is never fetched.
fn attachment_images(
    part: &Value,
    text: Option<&str>,
) -> Vec<crate::common::tool_images::ToolImageBlock> {
    if status(part) != "completed" {
        return Vec::new();
    }
    let text_bytes = serde_json::to_string(text.unwrap_or("")).map_or(0, |encoded| encoded.len());
    let Some(room) = TOOL_OUTPUT_READ_MAX_BYTES
        .checked_sub(text_bytes)
        .and_then(|room| room.checked_sub(64 * 1024))
        .filter(|room| *room > 0)
    else {
        return Vec::new();
    };
    let urls: Vec<&str> = state(part)
        .get("attachments")
        .and_then(Value::as_array)
        .map(|files| {
            files
                .iter()
                .filter_map(|file| file.get("url").and_then(Value::as_str))
                .filter(|url| url.starts_with("data:"))
                .collect()
        })
        .unwrap_or_default();
    bounded_image_blocks(urls, room)
}

/// What a finished `task` call answered, out of the envelope OpenCode wraps it in (`renderOutput` in
/// its `tool/task.ts`). None for a background task's launch notice: its child still works.
fn task_result(part: &Value) -> Option<String> {
    static ENVELOPE: OnceLock<Option<Regex>> = OnceLock::new();
    let output = tool_output(part)?;
    if status(part) == "error" {
        return Some(output.to_owned());
    }
    let envelope = ENVELOPE.get_or_init(|| {
        Regex::new(
            r"(?s)^<task(\s[^>]*)?>\s*(?:<summary>.*?</summary>\s*)?<task_(?:result|error)>\n?(.*)\n?</task_(?:result|error)>\s*</task>$",
        )
        .ok()
    });
    let Some(found) = envelope
        .as_ref()
        .and_then(|envelope| envelope.captures(output.trim()))
    else {
        return Some(output.to_owned());
    };
    let group = |index| found.get(index).map_or("", |found| found.as_str());
    if group(1).contains("state=\"running\"") {
        return None;
    }
    let result = group(2);
    let result = result.strip_suffix('\n').unwrap_or(result);
    (!result.is_empty()).then(|| result.to_owned())
}

/// The exit code of a finished command, when it ended with one.
fn exit_code(state: &Value) -> Option<i32> {
    let metadata = state.get("metadata")?;
    let code = metadata.get("exit").or_else(|| metadata.get("exitCode"))?;
    i32::try_from(code.as_i64()?).ok()
}

/// A time of a tool state or message, in milliseconds since the epoch.
fn time_of(value: &Value, key: &str) -> Option<i64> {
    value.get("time")?.get(key)?.as_i64()
}

/// Port of `project.ts:30-71` (`projectTool`): a finished tool part as the TurnItem its kind maps to.
/// Inputs may hold credentials, so a generic tool keeps its name and title but not its input.
pub(super) fn project_tool(part: &Value, turn_id: &str, now: &str, instance_id: &str) -> Value {
    project(part, turn_id, now, instance_id, false)
}

/// [project_tool] of a tool that still runs: the same row without an end, an output or a result.
pub(super) fn project_running_tool(
    part: &Value,
    turn_id: &str,
    now: &str,
    instance_id: &str,
) -> Value {
    let mut row = project(part, turn_id, now, instance_id, true);
    if let Some(fields) = row.as_object_mut() {
        fields.insert("completedAt".into(), Value::Null);
    }
    row
}

fn project(part: &Value, turn_id: &str, now: &str, instance_id: &str, running: bool) -> Value {
    let id = part.get("id").and_then(Value::as_str).unwrap_or("");
    let name = part.get("tool").and_then(Value::as_str).unwrap_or("");
    let state = state(part);
    let input = state.get("input");
    let output = tool_output(part).filter(|_| !running);
    let title = state.get("title").and_then(Value::as_str);
    let started_at = time_of(state, "start").and_then(iso_from_ms);
    let base = ItemBase {
        id,
        turn_id,
        driver: DRIVER,
        native_id: Some(id),
        strength: None,
        parent_item_id: None,
        status: Some(match status(part) {
            _ if running => "running",
            "error" => "failed",
            _ => "completed",
        }),
        title,
        started_at: started_at.as_deref(),
        completed_at: None,
        now,
    };
    let text = |keys: &[&str]| -> String {
        keys.iter()
            .find_map(|key| {
                input
                    .and_then(|input| input.get(*key))
                    .and_then(Value::as_str)
            })
            .unwrap_or("")
            .to_owned()
    };
    let norm = name.to_lowercase();
    if norm == "task" {
        let described = text(&["description"]);
        let base = ItemBase {
            title: title.or((!described.is_empty()).then_some(described.as_str())),
            ..base
        };
        return item(
            &base,
            "subagent",
            body([
                // The part's own id: its first reports come before the child session has one.
                ("subagentId", json!(id)),
                ("origin", json!("provider_native")),
                ("driver", json!(DRIVER)),
                ("providerInstanceId", json!(instance_id)),
                ("childThreadId", Value::Null),
                ("prompt", json!(text(&["prompt"]))),
                ("result", json!(task_result(part).filter(|_| !running))),
            ]),
        );
    }
    // A Google Workspace tool stays a tool row whatever its name contains, so the store can tell
    // that its output must not be kept.
    let mcp = norm.starts_with("mcp__")
        || norm.starts_with("goat_")
        || goat2_contracts::google_connector_of_tool_name(name).is_some();
    if !mcp && (norm.contains("bash") || norm.contains("shell")) {
        let mut fields = body([("input", json!(text(&["command", "cmd"])))]);
        fields.extend(tool_output_fields(output, TOOL_OUTPUT_READ_MAX_BYTES));
        if let Some(code) = exit_code(state).filter(|_| !running) {
            fields.insert("exitCode".into(), json!(code));
        }
        return item(&base, "command_execution", fields);
    }
    if !mcp && (norm.contains("edit") || norm.contains("write") || norm.contains("patch")) {
        let metadata = (status(part) == "completed")
            .then(|| state.get("metadata"))
            .flatten()
            .filter(|metadata| metadata.is_object());
        let non_blank = |key: &str| {
            metadata
                .and_then(|metadata| metadata.get(key))
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
        };
        let file = text(&["filePath", "path", "file"]);
        let mut fields = body([(
            "fileName",
            json!(if file.is_empty() { name } else { &file }),
        )]);
        if running {
            return item(&base, "file_change", fields);
        }
        match non_blank("diff").or_else(|| non_blank("patch")) {
            Some(diff) => fields.insert("patch".into(), json!(diff)),
            None => fields.insert("patchOmitted".into(), json!(true)),
        };
        return item(&base, "file_change", fields);
    }
    if !mcp && (norm.contains("web") || norm == "codesearch" || norm == "code_search") {
        let url = text(&["url"]);
        let url = url.trim();
        let query = text(&["query", "pattern"]);
        let query = if query.is_empty() { url } else { &query };
        let mut fields = Map::new();
        if !query.is_empty() {
            fields.insert("patterns".into(), json!([query]));
        }
        if let Some(output) = output.filter(|output| !output.trim().is_empty()) {
            let mut result = body([("snippet", json!(utf16_prefix(output, SNIPPET_MAX)))]);
            if !url.is_empty() {
                result.insert("url".into(), json!(url));
            }
            fields.insert("results".into(), json!([result]));
        }
        return item(&base, "web_search", fields);
    }
    let images = if running {
        Vec::new()
    } else {
        attachment_images(part, output)
    };
    let mut fields = body([("toolName", json!(name)), ("input", Value::Null)]);
    if images.is_empty() {
        fields.extend(tool_output_fields(output, TOOL_OUTPUT_READ_MAX_BYTES));
    } else {
        fields.extend(tool_value_fields(
            with_tool_images(output, &images),
            TOOL_OUTPUT_READ_MAX_BYTES,
        ));
    }
    if let Some(title) = title.filter(|title| !title.is_empty()) {
        fields.insert("toolSummary".into(), json!(title));
    }
    item(&base, "dynamic_tool", fields)
}

/// The text parts of a message somebody wrote (not the ones OpenCode added), joined.
fn written_text(parts: &[Value]) -> Option<String> {
    let flag = |part: &Value, key: &str| part.get(key).and_then(Value::as_bool) == Some(true);
    let texts: Vec<&str> = parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter(|part| !flag(part, "synthetic") && !flag(part, "ignored"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .filter(|text| !text.trim().is_empty())
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n\n"))
}

/// A child session's message history as a transcript, oldest first and raw: the core scrubs and
/// cuts it. Reasoning and tool arguments stay out, as does what a Google Workspace tool read.
pub(super) fn subagent_detail(messages: &[Value]) -> SubagentDetail {
    let mut steps = Vec::new();
    let mut times = Vec::new();
    let mut model = None;
    let mut result = None;
    for message in messages {
        let info = message.get("info").unwrap_or(&Value::Null);
        let parts = message
            .get("parts")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let text = written_text(parts);
        let created = time_of(info, "created");
        let mut push = |step: SubagentStep, at: Option<i64>| {
            times.extend(at);
            steps.push(SubagentStep {
                at: at.and_then(iso_from_ms).map(IsoDateTime),
                ..step
            });
        };
        let step = |kind, text| SubagentStep {
            kind,
            at: None,
            model: None,
            text,
            tools: None,
            error: None,
        };
        result = None;
        if info.get("role").and_then(Value::as_str) != Some("assistant") {
            if text.is_some() {
                push(step(SubagentStepKind::Input, text), created);
            }
            continue;
        }
        let tools: Vec<&Value> = parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("tool"))
            .collect();
        let tool_name = |part: &Value| part.get("tool").and_then(Value::as_str).map(str::to_owned);
        let names: Vec<String> = tools.iter().filter_map(|part| tool_name(part)).collect();
        let failed = info.get("error").is_some_and(|error| !error.is_null());
        if let Some(name) = info.get("modelID").and_then(Value::as_str) {
            model = Some(name.to_owned());
        }
        let completed = time_of(info, "completed");
        let asks_tools = info.get("finish").and_then(Value::as_str) == Some("tool-calls");
        if completed.is_some() && !failed && !asks_tools {
            result.clone_from(&text);
        }
        if text.is_some() || !names.is_empty() || failed {
            let said = SubagentStep {
                model: model.clone(),
                tools: (!names.is_empty()).then_some(names),
                error: failed.then_some(true),
                ..step(SubagentStepKind::Model, text)
            };
            push(said, created);
        }
        for part in tools {
            if !matches!(status(part), "completed" | "error") {
                continue;
            }
            let name = tool_name(part).unwrap_or_default();
            let private = goat2_contracts::google_connector_of_tool_name(&name).is_some();
            let output = tool_output(part).filter(|_| !private).map(str::to_owned);
            let answered = SubagentStep {
                tools: Some(vec![name]),
                error: (status(part) == "error").then_some(true),
                ..step(SubagentStepKind::ToolOutput, output)
            };
            push(answered, time_of(state(part), "end"));
        }
        times.extend(completed);
    }
    let span = times.iter().max().zip(times.iter().min());
    SubagentDetail {
        activity: SubagentActivity {
            steps,
            truncated: false,
        },
        result,
        model,
        duration_ms: span
            .and_then(|(last, first)| u64::try_from(last - first).ok())
            .filter(|ms| *ms > 0),
    }
}

fn body<const N: usize>(fields: [(&str, Value); N]) -> Map<String, Value> {
    fields
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
