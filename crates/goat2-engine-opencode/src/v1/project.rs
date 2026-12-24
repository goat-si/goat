//! OpenCode 1.x tool parts as TurnItems.
//!
//! Port of `apps/engine-helper/src/engines/opencode/project.ts` (adapted there from v1
//! `packages/provider-opencode/src/server/toolItems.ts`).

use serde_json::{Map, Value, json};

use crate::common::{
    items::{ItemBase, TOOL_OUTPUT_READ_MAX_BYTES, item, tool_output_fields, tool_value_fields},
    tool_images::{bounded_image_blocks, with_tool_images},
};

/// The driver slug every OpenCode item carries in `nativeItemRef.driver`.
pub(super) const DRIVER: &str = "opencode";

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

/// Port of `project.ts:30-71` (`projectTool`): a finished tool part as the TurnItem its kind maps to.
/// Inputs may hold credentials, so a generic tool keeps its name and title but not its input.
pub(super) fn project_tool(part: &Value, turn_id: &str, now: &str, instance_id: &str) -> Value {
    let id = part.get("id").and_then(Value::as_str).unwrap_or("");
    let name = part.get("tool").and_then(Value::as_str).unwrap_or("");
    let state = state(part);
    let input = state.get("input");
    let output = tool_output(part);
    let title = state.get("title").and_then(Value::as_str);
    let base = ItemBase {
        id,
        turn_id,
        driver: DRIVER,
        native_id: Some(id),
        strength: None,
        parent_item_id: None,
        status: Some(if status(part) == "error" {
            "failed"
        } else {
            "completed"
        }),
        title,
        started_at: None,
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
        let child = state
            .get("metadata")
            .and_then(|metadata| metadata.get("sessionId"))
            .and_then(Value::as_str)
            .unwrap_or(id);
        return item(
            &base,
            "subagent",
            body([
                ("subagentId", json!(child)),
                ("origin", json!("provider_native")),
                ("driver", json!(DRIVER)),
                ("providerInstanceId", json!(instance_id)),
                ("childThreadId", Value::Null),
                ("prompt", json!(text(&["prompt"]))),
                ("result", Value::Null),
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
        match non_blank("diff").or_else(|| non_blank("patch")) {
            Some(diff) => fields.insert("patch".into(), json!(diff)),
            None => fields.insert("patchOmitted".into(), json!(true)),
        };
        return item(&base, "file_change", fields);
    }
    if !mcp && (norm.contains("web") || norm == "codesearch" || norm == "code_search") {
        let query = text(&["query", "pattern"]);
        let fields = if query.is_empty() {
            Map::new()
        } else {
            body([("patterns", json!([query]))])
        };
        return item(&base, "web_search", fields);
    }
    let images = attachment_images(part, output);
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

fn body<const N: usize>(fields: [(&str, Value); N]) -> Map<String, Value> {
    fields
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
