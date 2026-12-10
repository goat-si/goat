//! Terminal OpenCode 2 tool-event projection.

use regex::Regex;
use serde_json::{Map, Value, json};

use super::todo_list;
use crate::common::items::{
    ItemBase, TOOL_OUTPUT_READ_MAX_BYTES, item, tool_output_fields, tool_value_fields,
};

pub(in crate::v2) struct Subagent<'a> {
    pub id: &'a str,
    pub instance_id: &'a str,
    pub child_thread_id: Option<&'a str>,
}
pub(in crate::v2) struct Context<'a> {
    pub turn_id: &'a str,
    pub session_id: &'a str,
    pub message_id: &'a str,
    pub tool_id: &'a str,
    pub name: &'a str,
    pub input: &'a Value,
    pub now: &'a str,
    pub started_at: Option<&'a str>,
    pub title: Option<&'a str>,
    pub todo_plan_id: Option<&'a str>,
    pub subagent: Option<Subagent<'a>>,
}

fn string<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
    })
}

fn text_of(value: &Value) -> Option<String> {
    let parts = value.as_array()?;
    if parts.is_empty() {
        return None;
    }
    let mut texts = Vec::new();
    for part in parts {
        match part.get("type")?.as_str()? {
            "text" => {
                let text = part.get("text")?.as_str()?;
                if !text.is_empty() {
                    texts.push(text);
                }
            }
            "file" => {
                part.get("uri")?.as_str()?;
                part.get("mime")?.as_str()?;
                if part.get("name").is_some_and(|name| !name.is_string()) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(texts.join("\n"))
}

fn read_output(output: &str) -> Result<String, &'static str> {
    let header = Regex::new(r"^<path>[^\r\n]+</path>\r?\n<type>(directory|file)</type>\r?\n")
        .map_err(|_| "OpenCode projection failed")?;
    let Some(found) = header.captures(output) else {
        return Ok(output.into());
    };
    let Some(full) = found.get(0) else {
        return Err("OpenCode projection failed");
    };
    let body = &output[full.end()..];
    let pattern = if found
        .get(1)
        .is_some_and(|kind| kind.as_str() == "directory")
    {
        r"^<entries>\r?\n([\s\S]*?)\r?\n</entries>(\r?\n|$)"
    } else {
        r"^<content>(?:\r?\n)?([\s\S]*?)\r?\n</content>(\r?\n|$)"
    };
    let re = Regex::new(pattern).map_err(|_| "OpenCode projection failed")?;
    if let Some(captures) = re.captures(body) {
        let whole = captures.get(0).ok_or("OpenCode projection failed")?;
        let inner = captures.get(1).ok_or("OpenCode projection failed")?;
        let suffix = captures.get(2).ok_or("OpenCode projection failed")?;
        return Ok(format!(
            "{}{}{}",
            inner.as_str(),
            suffix.as_str(),
            &body[whole.end()..]
        ));
    }
    Ok(output.into())
}

fn dynamic_output(output: &str, content: Option<&Value>) -> Result<Value, &'static str> {
    let Some(parts) = content.and_then(Value::as_array) else {
        return Ok(json!(output));
    };
    let image =
        Regex::new(r"(?i)^data:(image/(?:png|jpeg|gif|webp));base64,([A-Za-z0-9+/]+={0,2})$")
            .map_err(|_| "OpenCode projection failed")?;
    let mut blocks = Vec::new();
    for part in parts {
        if part.get("type").and_then(Value::as_str) != Some("file") {
            continue;
        }
        let Some(uri) = part.get("uri").and_then(Value::as_str) else {
            continue;
        };
        if let Some(found) = image.captures(uri) {
            let (Some(mime), Some(data)) = (found.get(1), found.get(2)) else {
                continue;
            };
            blocks.push(json!({"type":"image","mimeType":mime.as_str(),"data":data.as_str()}));
            if blocks.len() == 8 {
                break;
            }
        }
    }
    if blocks.is_empty() {
        return Ok(json!(output));
    }
    if !output.is_empty() {
        blocks.insert(0, json!({"type":"text","text":output}));
    }
    Ok(json!(blocks))
}

/// Port of `apps/engine-helper/src/engines/opencode2/project.ts:104-141`.
/// Returns a helper event or None for a malformed or mismatched native completion.
pub(in crate::v2) fn project_tool_completion(
    event: &Value,
    ctx: &Context<'_>,
) -> Result<Option<Value>, &'static str> {
    let Some(kind) = event.get("type").and_then(Value::as_str) else {
        return Ok(None);
    };
    if kind != "session.tool.success" && kind != "session.tool.failed" {
        return Ok(None);
    }
    let Some(data) = event.get("data").and_then(Value::as_object) else {
        return Ok(None);
    };
    if [
        ctx.turn_id,
        ctx.session_id,
        ctx.message_id,
        ctx.tool_id,
        ctx.name,
    ]
    .iter()
    .any(|value| value.is_empty())
        || !ctx.input.is_object()
        || data.get("id").and_then(Value::as_str) != Some(ctx.tool_id)
        || data.get("sessionID").and_then(Value::as_str) != Some(ctx.session_id)
        || data.get("assistantMessageID").and_then(Value::as_str) != Some(ctx.message_id)
        || !data.get("executed").is_some_and(Value::is_boolean)
    {
        return Ok(None);
    }
    let success = kind == "session.tool.success";
    let content = if success { data.get("content") } else { None };
    let output = if success {
        content.and_then(text_of)
    } else {
        data.get("error").and_then(|error| {
            error.get("type")?.as_str()?;
            Some(error.get("message")?.as_str()?.to_owned())
        })
    };
    let Some(output) = output else {
        return Ok(None);
    };
    let metadata = data.get("metadata");
    if metadata.is_some_and(|metadata| !metadata.is_object()) {
        return Ok(None);
    }
    let normalized = ctx.name.to_lowercase();
    let mcp = ctx.name.starts_with("mcp__") || ctx.name.starts_with("goat_");
    let command = !mcp && (normalized.contains("bash") || normalized.contains("shell"));
    let exit = if success && command {
        metadata.and_then(|metadata| {
            ["exit", "exitCode"].iter().find_map(|key| {
                metadata
                    .get(*key)
                    .filter(|value| value.as_f64().is_some_and(f64::is_finite))
            })
        })
    } else {
        None
    };
    let status = if !success {
        if data
            .get("error")
            .and_then(|error| error.get("type"))
            .and_then(Value::as_str)
            == Some("aborted")
        {
            "interrupted"
        } else {
            "failed"
        }
    } else if exit.and_then(Value::as_f64).is_some_and(|exit| exit != 0.0) {
        "failed"
    } else {
        "completed"
    };
    let base = ItemBase {
        id: ctx.tool_id,
        turn_id: ctx.turn_id,
        driver: "opencode",
        native_id: Some(ctx.tool_id),
        strength: None,
        parent_item_id: None,
        status: Some(status),
        title: ctx.title,
        started_at: ctx.started_at,
        completed_at: None,
        now: ctx.now,
    };
    let mut body = Map::new();
    let projected = if ctx.name == "subagent" {
        let Some(sub) = &ctx.subagent else {
            return Ok(None);
        };
        let Some(prompt) = ctx.input.get("prompt").and_then(Value::as_str) else {
            return Ok(None);
        };
        if sub.id.is_empty() || sub.instance_id.is_empty() {
            return Ok(None);
        }
        let title = string(ctx.input, &["description"]).or(ctx.title);
        if success
            && metadata
                .and_then(|metadata| metadata.get("status"))
                .and_then(Value::as_str)
                == Some("running")
        {
            return Ok(Some(
                json!({"type":"subagent_update","turnId":ctx.turn_id,"subagentId":sub.id,"status":"running","title":title,"progress":null}),
            ));
        }
        let pattern = Regex::new(r"(?s)^<subagent\b[^>]*>\n?(.*?)\n?</subagent>$")
            .map_err(|_| "OpenCode projection failed")?;
        let result = if success {
            pattern
                .captures(output.trim())
                .and_then(|matches| matches.get(1))
                .map_or(output.as_str(), |found| found.as_str())
        } else {
            output.as_str()
        };
        let base = ItemBase { title, ..base };
        item(
            &base,
            "subagent",
            Map::from_iter([
                ("subagentId".into(), json!(sub.id)),
                ("origin".into(), json!("provider_native")),
                ("driver".into(), json!("opencode")),
                ("providerInstanceId".into(), json!(sub.instance_id)),
                ("childThreadId".into(), json!(sub.child_thread_id)),
                ("prompt".into(), json!(prompt)),
                ("result".into(), json!(result)),
            ]),
        )
    } else if let Some(todo) = (ctx.name == "todowrite" && success)
        .then(|| {
            metadata.and_then(|metadata| {
                todo_list(
                    metadata,
                    ctx.session_id,
                    ctx.turn_id,
                    ctx.tool_id,
                    ctx.todo_plan_id,
                    ctx.now,
                    ctx.started_at,
                )
            })
        })
        .flatten()
    {
        todo
    } else if command {
        let fallback =
            serde_json::to_string_pretty(ctx.input).map_err(|_| "OpenCode projection failed")?;
        body.insert(
            "input".into(),
            json!(string(ctx.input, &["command", "cmd"]).unwrap_or(&fallback)),
        );
        body.extend(tool_output_fields(
            Some(&output),
            TOOL_OUTPUT_READ_MAX_BYTES,
        ));
        if let Some(exit) = exit {
            body.insert("exitCode".into(), exit.clone());
        }
        item(&base, "command_execution", body)
    } else if !mcp
        && normalized != "todowrite"
        && ["edit", "write", "patch"]
            .iter()
            .any(|word| normalized.contains(word))
    {
        body.insert(
            "fileName".into(),
            json!(string(ctx.input, &["filePath", "path", "file"]).unwrap_or(ctx.name)),
        );
        let diff = if success {
            metadata.and_then(|metadata| string(metadata, &["diff", "patch"]))
        } else if status == "failed" && !output.trim().is_empty() {
            Some(output.as_str())
        } else {
            None
        };
        if let Some(diff) = diff {
            let mut fields = tool_output_fields(Some(diff), TOOL_OUTPUT_READ_MAX_BYTES);
            if let Some(value) = fields.remove("output") {
                body.insert("diffStr".into(), value);
            }
            if fields.contains_key("outputOmitted") {
                body.insert("patchOmitted".into(), json!(true));
            }
        }
        item(&base, "file_change", body)
    } else if !mcp
        && (normalized.contains("web") || normalized == "codesearch" || normalized == "code_search")
    {
        if let Some(pattern) = string(ctx.input, &["query", "url", "pattern"]) {
            body.insert("patterns".into(), json!([pattern]));
        }
        if !output.trim().is_empty() {
            let snippet = String::from_utf16(&output.encode_utf16().take(8000).collect::<Vec<_>>())
                .map_err(|_| "OpenCode search preview could not be represented")?;
            let mut result = Map::from_iter([("snippet".into(), json!(snippet))]);
            if let Some(url) = string(ctx.input, &["url"]) {
                result.insert("url".into(), json!(url.trim()));
            }
            body.insert("results".into(), json!([result]));
        }
        item(&base, "web_search", body)
    } else {
        body.insert("toolName".into(), json!(ctx.name));
        body.insert("input".into(), ctx.input.clone());
        let output = if ctx.name == "read" {
            read_output(&output)?
        } else {
            output
        };
        body.extend(tool_value_fields(
            Some(dynamic_output(&output, content)?),
            TOOL_OUTPUT_READ_MAX_BYTES,
        ));
        item(&base, "dynamic_tool", body)
    };
    Ok(Some(
        json!({"type":"item_completed","turnId":ctx.turn_id,"item":projected,"locator":null}),
    ))
}
