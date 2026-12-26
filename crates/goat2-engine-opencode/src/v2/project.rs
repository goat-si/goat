//! Terminal OpenCode 2 tool events as turn items.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/project.ts:1-142`. Invalid or mismatched
//! events project to `None`, never to a fabricated item.

use std::sync::OnceLock;

use goat2_contracts::{IsoDateTime, SubagentActivity, SubagentStep, SubagentStepKind};
use goat2_engine_api::SubagentDetail;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::common::items::{
    ItemBase, TOOL_OUTPUT_READ_MAX_BYTES, item, tool_output_fields, tool_value_fields,
};
use crate::seam::utf16_prefix;
use crate::sink::iso_from_ms;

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

/// The item kind a tool's name maps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolKind {
    Subagent,
    Command,
    FileChange,
    Web,
    Dynamic,
}

fn tool_kind(name: &str) -> ToolKind {
    let normalized = name.to_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|part| normalized.contains(part));
    // A Google Workspace tool stays a tool row whatever its name contains, so the store can tell
    // that its output must not be kept.
    let mcp = name.starts_with("mcp__")
        || name.starts_with("goat_")
        || goat2_contracts::google_connector_of_tool_name(name).is_some();
    match name {
        "subagent" => ToolKind::Subagent,
        _ if mcp => ToolKind::Dynamic,
        _ if has(&["bash", "shell"]) => ToolKind::Command,
        _ if normalized != "todowrite" && has(&["edit", "write", "patch"]) => ToolKind::FileChange,
        _ if has(&["web"]) || matches!(normalized.as_str(), "codesearch" | "code_search") => {
            ToolKind::Web
        }
        _ => ToolKind::Dynamic,
    }
}

/// The command a shell tool runs, or its whole input when it names none.
fn command_shown(input: &Value) -> String {
    string(input, &["command", "cmd"])
        .map(str::to_owned)
        .unwrap_or_else(|| serde_json::to_string_pretty(input).unwrap_or_default())
}

/// A generic tool's input without the values of credential-named fields.
fn safe_input(input: &Value) -> Value {
    let mut input = input.clone();
    goat2_secret_redaction::redact_json_credentials(&mut input);
    input
}

fn subagent_body(sub: &SubagentIds, prompt: &str, result: Option<&str>) -> Map<String, Value> {
    Map::from_iter([
        ("subagentId".to_owned(), json!(sub.id)),
        ("origin".to_owned(), json!("provider_native")),
        ("driver".to_owned(), json!("opencode")),
        ("providerInstanceId".to_owned(), json!(sub.instance_id)),
        ("childThreadId".to_owned(), json!(sub.child_thread_id)),
        ("prompt".to_owned(), json!(prompt)),
        ("result".to_owned(), json!(result)),
    ])
}

/// The live row of a tool that was called and still runs. `progress`: the metadata of its latest
/// progress event, which may name a subagent's title and progress.
pub(super) fn project_tool_start(context: &ToolContext, progress: Option<&Value>) -> Option<Value> {
    let input = &context.input;
    if !input.is_object() {
        return None;
    }
    let mut title = context.title.as_deref();
    let (kind, body) = match tool_kind(&context.name) {
        ToolKind::Subagent => {
            let sub = context.subagent.as_ref()?;
            let progress = progress.unwrap_or(&Value::Null);
            title = string(progress, &["title"])
                .or(string(input, &["description"]))
                .or(title);
            let prompt = string(input, &["prompt"]).unwrap_or_default();
            let mut body = subagent_body(sub, prompt, None);
            if let Some(progress) = string(progress, &["progress"]) {
                body.insert("progress".into(), json!(progress));
            }
            ("subagent", body)
        }
        ToolKind::Command => (
            "command_execution",
            Map::from_iter([("input".to_owned(), json!(command_shown(input)))]),
        ),
        ToolKind::FileChange => {
            let file = string(input, &["filePath", "path", "file"]).unwrap_or(&context.name);
            (
                "file_change",
                Map::from_iter([("fileName".to_owned(), json!(file))]),
            )
        }
        ToolKind::Web => {
            let pattern = string(input, &["query", "url", "pattern"]);
            let patterns = pattern.map(|pattern| ("patterns".to_owned(), json!([pattern])));
            ("web_search", Map::from_iter(patterns))
        }
        ToolKind::Dynamic => (
            "dynamic_tool",
            Map::from_iter([
                ("toolName".to_owned(), json!(context.name)),
                ("input".to_owned(), safe_input(input)),
            ]),
        ),
    };
    let mut row = item(&base(context, "running", title), kind, body);
    if let Some(fields) = row.as_object_mut() {
        fields.insert("completedAt".into(), Value::Null);
    }
    Some(row)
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
    let tool = tool_kind(name);
    let exit = if success && tool == ToolKind::Command {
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
    let projected = if tool == ToolKind::Subagent {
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
        let body = subagent_body(sub, prompt, Some(&result));
        item(&base(context, status, described), "subagent", body)
    } else {
        let todo = if name == "todowrite" && success {
            project_todo_list(metadata, context)
        } else {
            None
        };
        if let Some(todo) = todo {
            todo
        } else if tool == ToolKind::Command {
            let mut body = Map::from_iter([("input".to_owned(), json!(command_shown(input)))]);
            body.extend(tool_output_fields(
                Some(&output),
                TOOL_OUTPUT_READ_MAX_BYTES,
            ));
            if let Some(exit) = exit {
                body.insert("exitCode".into(), js_number(exit));
            }
            item(&base(context, status, title), "command_execution", body)
        } else if tool == ToolKind::FileChange {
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
        } else if tool == ToolKind::Web {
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
                ("input".to_owned(), safe_input(input)),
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

/// Lay the text a child streamed over its message history (oldest first): a text the history does
/// not have yet, or has less of, is taken from the stream. `texts`: by
/// `<assistantMessageID>:<ordinal>`, in arrival order.
fn with_live_texts(messages: &mut Vec<Value>, texts: &[(String, String)]) {
    for (key, live) in texts {
        let Some((id, ordinal)) = key.rsplit_once(':') else {
            continue;
        };
        let ordinal: usize = ordinal.parse().unwrap_or(0);
        let known = messages
            .iter()
            .position(|message| message.get("id").and_then(Value::as_str) == Some(id));
        let index = known.unwrap_or_else(|| {
            messages.push(json!({"id": id, "type": "assistant", "content": []}));
            messages.len() - 1
        });
        let Some(content) = messages[index]
            .get_mut("content")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let part = content
            .iter_mut()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .nth(ordinal);
        match part {
            Some(part) => {
                let stored = part.get("text").and_then(Value::as_str).map_or(0, str::len);
                if stored < live.len() {
                    part["text"] = json!(live);
                }
            }
            None => content.push(json!({"type": "text", "text": live})),
        }
    }
}

/// A child session's message history (oldest first) and the text it streamed since as a transcript,
/// raw: the core scrubs and cuts it. System messages, reasoning and tool arguments stay out, as does
/// what a Google Workspace tool read. `truncated`: the history goes back further.
pub(super) fn subagent_detail(
    mut messages: Vec<Value>,
    texts: &[(String, String)],
    truncated: bool,
) -> SubagentDetail {
    with_live_texts(&mut messages, texts);
    let time = |value: &Value, key: &str| value.get("time")?.get(key)?.as_i64();
    let mut steps = Vec::new();
    let mut times = Vec::new();
    let mut model = None;
    let mut result = None;
    for message in &messages {
        let step = |kind, text| SubagentStep {
            kind,
            at: None,
            model: None,
            text,
            tools: None,
            error: None,
        };
        let mut push = |step: SubagentStep, at: Option<i64>| {
            times.extend(at);
            steps.push(SubagentStep {
                at: at.and_then(iso_from_ms).map(IsoDateTime),
                ..step
            });
        };
        let created = time(message, "created");
        match message.get("type").and_then(Value::as_str) {
            Some("assistant") => {}
            Some("user") => {
                result = None;
                if let Some(text) = string(message, &["text"]) {
                    let asked = step(SubagentStepKind::Input, Some(text.to_owned()));
                    push(asked, created);
                }
                continue;
            }
            _ => continue,
        }
        let content = message
            .get("content")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let of = |kind: &'static str| {
            content
                .iter()
                .filter(move |part| part.get("type").and_then(Value::as_str) == Some(kind))
        };
        let texts: Vec<&str> = of("text")
            .filter_map(|part| string(part, &["text"]))
            .collect();
        let text = (!texts.is_empty()).then(|| texts.join("\n\n"));
        let names: Vec<String> = of("tool")
            .filter_map(|part| string(part, &["name"]).map(str::to_owned))
            .collect();
        let failed = message.get("error").is_some_and(|error| !error.is_null());
        let own_model = message
            .get("model")
            .and_then(|model| string(model, &["id"]))
            .map(str::to_owned);
        model = own_model.clone().or(model);
        let completed = time(message, "completed");
        let asks_tools = message.get("finish").and_then(Value::as_str) == Some("tool-calls");
        result = text
            .clone()
            .filter(|_| completed.is_some() && !failed && !asks_tools);
        if text.is_some() || !names.is_empty() || failed {
            let said = SubagentStep {
                model: own_model,
                tools: (!names.is_empty()).then_some(names),
                error: failed.then_some(true),
                ..step(SubagentStepKind::Model, text)
            };
            push(said, created);
        }
        for part in of("tool") {
            let state = part.get("state").unwrap_or(&Value::Null);
            let error = match state.get("status").and_then(Value::as_str) {
                Some("completed") => false,
                Some("error") => true,
                _ => continue,
            };
            let output = if error {
                state
                    .get("error")
                    .and_then(|error| string(error, &["message"]).map(str::to_owned))
            } else {
                text_of(state.get("content")).filter(|text| !text.is_empty())
            };
            let name = string(part, &["name"]).unwrap_or_default();
            let private = goat2_contracts::google_connector_of_tool_name(name).is_some();
            let answered = SubagentStep {
                tools: Some(vec![name.to_owned()]),
                error: error.then_some(true),
                ..step(SubagentStepKind::ToolOutput, output.filter(|_| !private))
            };
            push(answered, time(part, "completed"));
        }
        times.extend(completed);
    }
    let span = times.iter().max().zip(times.iter().min());
    SubagentDetail {
        activity: SubagentActivity { steps, truncated },
        result,
        model,
        duration_ms: span
            .and_then(|(last, first)| u64::try_from(last - first).ok())
            .filter(|ms| *ms > 0),
    }
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
