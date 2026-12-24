//! Terminal OpenCode 2 tool events as turn items.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/project.ts:1-142`. Invalid or mismatched
//! events project to `None`, never to a fabricated item.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::common::items::{
    ItemBase, TOOL_OUTPUT_READ_MAX_BYTES, item, tool_output_fields, tool_value_fields,
};

/// The subagent identities the caller owns (`project.ts:23`).
#[derive(Debug, Clone)]
pub(super) struct SubagentIds {
    pub id: String,
    pub instance_id: String,
    pub child_thread_id: Option<String>,
}

/// State accumulated from input.started/called, and identities allocated by the caller
/// (`project.ts:10-24` `ToolProjectionContext`).
#[derive(Debug, Clone)]
pub(super) struct ToolContext {
    pub turn_id: String,
    pub session_id: String,
    pub assistant_message_id: String,
    pub tool_id: String,
    pub name: String,
    pub input: Value,
    pub now: String,
    pub started_at: Option<String>,
    pub title: Option<String>,
    /// Stable plan id; the caller keeps it across todo updates.
    pub todo_plan_id: Option<String>,
    pub subagent: Option<SubagentIds>,
}

/// What a terminal tool event projects to.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Projected {
    /// `item_completed` without a locator.
    Item(Value),
    /// A background subagent was launched (`subagent_update` running).
    SubagentRunning {
        subagent_id: String,
        title: Option<String>,
    },
}

/// First key holding a non-blank string (`project.ts:27-31` `string`).
fn string<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let object = value.as_object()?;
    keys.iter().find_map(|key| {
        object
            .get(*key)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
    })
}

/// First key holding a finite number (`project.ts:32-36` `number`).
fn number(value: Option<&Value>, keys: &[&str]) -> Option<f64> {
    let object = value?.as_object()?;
    keys.iter().find_map(|key| {
        object
            .get(*key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
    })
}

fn base<'a>(context: &'a ToolContext, status: &'a str, title: Option<&'a str>) -> ItemBase<'a> {
    ItemBase {
        id: &context.tool_id,
        turn_id: &context.turn_id,
        driver: "opencode",
        native_id: Some(&context.tool_id),
        strength: None,
        parent_item_id: None,
        status: Some(status),
        title,
        started_at: context.started_at.as_deref(),
        completed_at: None,
        now: &context.now,
    }
}

/// `project.ts:52-64` `projectTodoList`.
pub(super) fn project_todo_list(metadata: Option<&Value>, context: &ToolContext) -> Option<Value> {
    let todos = metadata?.as_object()?.get("todos")?.as_array()?;
    let plan = context
        .todo_plan_id
        .as_deref()
        .filter(|plan| !plan.is_empty())?;
    if context.session_id.is_empty() || context.turn_id.is_empty() || context.tool_id.is_empty() {
        return None;
    }
    let valid = todos.iter().all(|todo| {
        todo.get("content").is_some_and(Value::is_string)
            && matches!(
                todo.get("status").and_then(Value::as_str),
                Some("pending" | "in_progress" | "completed" | "cancelled")
            )
    });
    if !valid {
        return None;
    }
    let steps: Vec<Value> = todos
        .iter()
        .enumerate()
        .filter_map(|(index, todo)| {
            let status = todo.get("status").and_then(Value::as_str)?;
            if status == "cancelled" {
                return None;
            }
            let content = todo.get("content").and_then(Value::as_str)?.trim();
            let text = if content.is_empty() { format!("Todo {}", index + 1) } else { content.to_owned() };
            let status = if status == "in_progress" { "running" } else { status };
            Some(json!({"id": format!("{}:{}", context.tool_id, index + 1), "text": text, "status": status}))
        })
        .collect();
    let mut base = base(context, "completed", Some("Todo list"));
    base.status = None;
    let body = Map::from_iter([
        ("planId".to_owned(), json!(plan)),
        ("steps".to_owned(), json!(steps)),
    ]);
    Some(item(&base, "todo_list", body))
}

/// `project.ts:66-70` `textOf`: text parts joined; `None` when the content is empty or malformed.
fn text_of(content: Option<&Value>) -> Option<String> {
    let parts = content?.as_array()?;
    if parts.is_empty() {
        return None;
    }
    let valid = parts
        .iter()
        .all(|part| match part.get("type").and_then(Value::as_str) {
            Some("text") => part.get("text").is_some_and(Value::is_string),
            Some("file") => {
                part.get("uri").is_some_and(Value::is_string)
                    && part.get("mime").is_some_and(Value::is_string)
                    && part.get("name").is_none_or(Value::is_string)
            }
            _ => false,
        });
    if !valid {
        return None;
    }
    let texts: Vec<&str> = parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .filter(|text| !text.is_empty())
        .collect();
    Some(texts.join("\n"))
}

/// Where `\r?\n</close>` first ends `inner` (lazily) with a line end or the text's end after it.
fn envelope_end(body: &str, start: usize, close: &str) -> Option<(usize, usize)> {
    let needle = format!("\n{close}");
    let mut from = start;
    while let Some(found) = body.get(from..).and_then(|rest| rest.find(&needle)) {
        let newline = from + found;
        let after = newline + needle.len();
        let inner_end = if newline > start && body.as_bytes()[newline - 1] == b'\r' {
            newline - 1
        } else {
            newline
        };
        let rest = &body[after..];
        if rest.is_empty() || rest.starts_with('\n') || rest.starts_with("\r\n") {
            return Some((inner_end, after));
        }
        from = newline + 1;
    }
    None
}

/// `project.ts:72-81` `readOutput`: unwrap the read tool's `<path>/<type>` envelope.
fn read_output(output: &str) -> String {
    static HEADER: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(header) = HEADER
        .get_or_init(|| {
            Regex::new(r"^<path>[^\r\n]+</path>\r?\n<type>(directory|file)</type>\r?\n").ok()
        })
        .as_ref()
    else {
        return output.to_owned();
    };
    let Some(found) = header.captures(output) else {
        return output.to_owned();
    };
    let (Some(whole), Some(kind)) = (found.get(0), found.get(1)) else {
        return output.to_owned();
    };
    let body = &output[whole.end()..];
    let (open, close, newline_optional) = if kind.as_str() == "directory" {
        ("<entries>", "</entries>", false)
    } else {
        ("<content>", "</content>", true)
    };
    let Some(after_open) = body.strip_prefix(open) else {
        return output.to_owned();
    };
    let mut start = open.len();
    if after_open.starts_with("\r\n") {
        start += 2;
    } else if after_open.starts_with('\n') {
        start += 1;
    } else if !newline_optional {
        return output.to_owned();
    }
    match envelope_end(body, start, close) {
        Some((inner_end, after)) => format!("{}{}", &body[start..inner_end], &body[after..]),
        None => output.to_owned(),
    }
}

/// `project.ts:83-93` `dynamicOutput`: text plus up to eight base64 images from data URIs.
fn dynamic_output(output: &str, content: Option<&Value>) -> Value {
    static IMAGE: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(parts) = content.and_then(Value::as_array) else {
        return json!(output);
    };
    let Some(pattern) = IMAGE
        .get_or_init(|| {
            Regex::new(r"(?i)^data:(image/(?:png|jpeg|gif|webp));base64,([A-Za-z0-9+/]+={0,2})$")
                .ok()
        })
        .as_ref()
    else {
        return json!(output);
    };
    let images: Vec<Value> = parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("file"))
        .filter_map(|part| part.get("uri").and_then(Value::as_str))
        .filter_map(|uri| {
            let found = pattern.captures(uri)?;
            Some(json!({"type": "image", "mimeType": found.get(1)?.as_str(), "data": found.get(2)?.as_str()}))
        })
        .take(8)
        .collect();
    if images.is_empty() {
        return json!(output);
    }
    let mut blocks = Vec::new();
    if !output.is_empty() {
        blocks.push(json!({"type": "text", "text": output}));
    }
    blocks.extend(images);
    Value::Array(blocks)
}

/// `project.ts:95-100` `fileChangeDiffFields`.
fn file_change_diff_fields(diff: Option<&str>) -> Map<String, Value> {
    let mut fields = Map::new();
    let Some(diff) = diff else {
        return fields;
    };
    let bounded = tool_output_fields(Some(diff), TOOL_OUTPUT_READ_MAX_BYTES);
    if bounded.contains_key("outputOmitted") {
        fields.insert("patchOmitted".into(), json!(true));
    } else if let Some(output) = bounded.get("output") {
        fields.insert("diffStr".into(), output.clone());
    }
    fields
}

/// The first `limit` UTF-16 units (JavaScript's `slice(0, limit)` on a string).
fn utf16_prefix(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (index, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > limit {
            return &text[..index];
        }
    }
    text
}

/// A finite number as JSON prints it from JavaScript (integers without a fraction).
fn js_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn subagent_result(output: &str) -> String {
    static WRAPPED: OnceLock<Option<Regex>> = OnceLock::new();
    let pattern =
        WRAPPED.get_or_init(|| Regex::new(r"(?s)^<subagent\b[^>]*>\n?(.*?)\n?</subagent>$").ok());
    pattern
        .as_ref()
        .and_then(|pattern| pattern.captures(output.trim()))
        .and_then(|found| found.get(1))
        .map_or_else(|| output.to_owned(), |inner| inner.as_str().to_owned())
}

/// `project.ts:103-142` `projectToolCompletion`.
pub(super) fn project_tool_completion(
    event: &Value,
    context: &ToolContext,
) -> Option<Vec<Projected>> {
    let kind = event.get("type").and_then(Value::as_str)?;
    let data = event.get("data").filter(|data| data.is_object())?;
    if (kind != "session.tool.success" && kind != "session.tool.failed")
        || context.turn_id.is_empty()
        || context.session_id.is_empty()
        || context.assistant_message_id.is_empty()
        || context.tool_id.is_empty()
        || context.name.is_empty()
        || data.get("id").and_then(Value::as_str) != Some(context.tool_id.as_str())
        || data.get("sessionID").and_then(Value::as_str) != Some(context.session_id.as_str())
        || data.get("assistantMessageID").and_then(Value::as_str)
            != Some(context.assistant_message_id.as_str())
        || !data.get("executed").is_some_and(Value::is_boolean)
        || !context.input.is_object()
    {
        return None;
    }
    let success = kind == "session.tool.success";
    let content = if success { data.get("content") } else { None };
    let error = data.get("error");
    let output = if success {
        text_of(content)
    } else {
        error
            .filter(|error| error.get("type").is_some_and(Value::is_string))
            .and_then(|error| error.get("message").and_then(Value::as_str))
            .map(str::to_owned)
    }?;
    let metadata = data.get("metadata");
    if metadata.is_some_and(|metadata| !metadata.is_object()) {
        return None;
    }
    let input = &context.input;
    let name = context.name.as_str();
    let normalized = name.to_lowercase();
    // A Google Workspace tool stays a tool row whatever its name contains, so the store can tell
    // that its output must not be kept.
    let mcp = name.starts_with("mcp__")
        || name.starts_with("goat_")
        || goat2_contracts::google_connector_of_tool_name(name).is_some();
    let command = !mcp && (normalized.contains("bash") || normalized.contains("shell"));
    let exit = if success && command {
        number(metadata, &["exit", "exitCode"])
    } else {
        None
    };
    let status = if !success {
        if error
            .and_then(|error| error.get("type"))
            .and_then(Value::as_str)
            == Some("aborted")
        {
            "interrupted"
        } else {
            "failed"
        }
    } else if exit.is_some_and(|exit| exit != 0.0) {
        "failed"
    } else {
        "completed"
    };
    let title = context.title.as_deref();
    let projected = if name == "subagent" {
        let sub = context
            .subagent
            .as_ref()
            .filter(|sub| !sub.id.is_empty() && !sub.instance_id.is_empty())?;
        let prompt = input.get("prompt").and_then(Value::as_str)?;
        let described = string(input, &["description"]).or(title);
        if success
            && metadata
                .and_then(|metadata| metadata.get("status"))
                .and_then(Value::as_str)
                == Some("running")
        {
            return Some(vec![Projected::SubagentRunning {
                subagent_id: sub.id.clone(),
                title: described.map(str::to_owned),
            }]);
        }
        let result = if success {
            subagent_result(&output)
        } else {
            output.clone()
        };
        let body = Map::from_iter([
            ("subagentId".to_owned(), json!(sub.id)),
            ("origin".to_owned(), json!("provider_native")),
            ("driver".to_owned(), json!("opencode")),
            ("providerInstanceId".to_owned(), json!(sub.instance_id)),
            ("childThreadId".to_owned(), json!(sub.child_thread_id)),
            ("prompt".to_owned(), json!(prompt)),
            ("result".to_owned(), json!(result)),
        ]);
        item(&base(context, status, described), "subagent", body)
    } else {
        let todo = if name == "todowrite" && success {
            project_todo_list(metadata, context)
        } else {
            None
        };
        if let Some(todo) = todo {
            todo
        } else if command {
            let shown = string(input, &["command", "cmd"])
                .map(str::to_owned)
                .unwrap_or_else(|| serde_json::to_string_pretty(input).unwrap_or_default());
            let mut body = Map::from_iter([("input".to_owned(), json!(shown))]);
            body.extend(tool_output_fields(
                Some(&output),
                TOOL_OUTPUT_READ_MAX_BYTES,
            ));
            if let Some(exit) = exit {
                body.insert("exitCode".into(), js_number(exit));
            }
            item(&base(context, status, title), "command_execution", body)
        } else if !mcp
            && normalized != "todowrite"
            && (normalized.contains("edit")
                || normalized.contains("write")
                || normalized.contains("patch"))
        {
            let diff = if success {
                string(metadata.unwrap_or(&Value::Null), &["diff", "patch"])
            } else {
                None
            }
            .or_else(|| {
                (status == "failed" && !output.trim().is_empty()).then_some(output.as_str())
            });
            let mut body = Map::from_iter([(
                "fileName".to_owned(),
                json!(string(input, &["filePath", "path", "file"]).unwrap_or(name)),
            )]);
            body.extend(file_change_diff_fields(diff));
            item(&base(context, status, title), "file_change", body)
        } else if !mcp
            && (normalized.contains("web")
                || normalized == "codesearch"
                || normalized == "code_search")
        {
            let mut body = Map::new();
            if let Some(pattern) = string(input, &["query", "url", "pattern"]) {
                body.insert("patterns".into(), json!([pattern]));
            }
            if !output.trim().is_empty() {
                let mut result = Map::new();
                if let Some(url) = string(input, &["url"]) {
                    result.insert("url".into(), json!(url.trim()));
                }
                result.insert("snippet".into(), json!(utf16_prefix(&output, 8000)));
                body.insert("results".into(), json!([result]));
            }
            item(&base(context, status, title), "web_search", body)
        } else {
            let shown = if name == "read" {
                read_output(&output)
            } else {
                output.clone()
            };
            let mut body = Map::from_iter([
                ("toolName".to_owned(), json!(name)),
                ("input".to_owned(), input.clone()),
            ]);
            body.extend(tool_value_fields(
                Some(dynamic_output(&shown, content)),
                TOOL_OUTPUT_READ_MAX_BYTES,
            ));
            item(&base(context, status, title), "dynamic_tool", body)
        }
    };
    Some(vec![Projected::Item(projected)])
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
