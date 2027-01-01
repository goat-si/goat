//! Claude Code stream-json frames: one JSON object per line on stdin and stdout.
//!
//! Shapes follow the TypeScript Agent SDK the GOAT v1 adapter runs
//! (`@anthropic-ai/claude-agent-sdk@0.3.276` `sdk.d.ts`, `sdk.mjs` `ProcessTransport`/`Query`) and lane D's
//! notes (`docs/parity/claude-stream-json.md` R7, R9, R13, R18-R19, R30): control requests are
//! `{type:"control_request",request_id,request:{subtype,...}}`, answers are
//! `{type:"control_response",response:{subtype:"success"|"error",request_id,response|error}}`,
//! either side may withdraw its own request with `control_cancel_request`, and everything else is an
//! SDK message (`system`, `assistant`, `user`, `result`, `stream_event`, ...).

use serde_json::{Map, Value, json};

/// One line read from the CLI.
#[derive(Debug, Clone, PartialEq)]
pub enum Inbound {
    /// Answer to a request this side sent.
    ControlResponse {
        request_id: String,
        result: Result<Value, String>,
    },
    /// A request from the CLI (`can_use_tool`, `elicitation`, `hook_callback`, ...).
    ControlRequest { request_id: String, request: Value },
    /// The CLI no longer needs the answer to one of its requests (R13).
    ControlCancel { request_id: String },
    /// `keep_alive`: ignored (R30).
    KeepAlive,
    /// Any SDK message.
    Message(Value),
}

/// Parse one stdout line. Unknown message types are kept as [Inbound::Message] (R31).
pub fn parse_line(line: &str) -> Result<Inbound, String> {
    let value: Value = serde_json::from_str(line).map_err(|error| error.to_string())?;
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return Err("frame without a type".to_string());
    };
    Ok(match kind {
        "control_response" => {
            let response = value.get("response").cloned().unwrap_or(Value::Null);
            let request_id = str_field(&response, "request_id").unwrap_or_default();
            let result = if response.get("subtype").and_then(Value::as_str) == Some("success") {
                Ok(response.get("response").cloned().unwrap_or(Value::Null))
            } else {
                Err(str_field(&response, "error")
                    .unwrap_or_else(|| "control request failed".into()))
            };
            Inbound::ControlResponse { request_id, result }
        }
        "control_request" => Inbound::ControlRequest {
            request_id: str_field(&value, "request_id").unwrap_or_default(),
            request: value.get("request").cloned().unwrap_or(Value::Null),
        },
        "control_cancel_request" => Inbound::ControlCancel {
            request_id: str_field(&value, "request_id").unwrap_or_default(),
        },
        "keep_alive" => Inbound::KeepAlive,
        _ => Inbound::Message(value),
    })
}

/// A string field of an object, if present.
pub fn str_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// `{type:"control_request",request_id,request}`.
pub fn control_request(request_id: &str, request: Value) -> Value {
    json!({"type": "control_request", "request_id": request_id, "request": request})
}

/// Success answer to a CLI request.
pub fn control_success(request_id: &str, response: Value) -> Value {
    json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": request_id, "response": response
    }})
}

/// Error answer to a CLI request.
pub fn control_error(request_id: &str, error: &str) -> Value {
    json!({"type": "control_response", "response": {
        "subtype": "error", "request_id": request_id, "error": error
    }})
}

/// v1 `makeClaudeUserMessage` (`ClaudeUserMessage.ts:8-41`): a root user frame with optional
/// `priority` and `uuid`.
pub fn user_message(content: Value, uuid: Option<&str>, priority: Option<&str>) -> Value {
    user_message_for_model(content, uuid, priority, None)
}

/// Like [`user_message`], additionally folding trailing user text into a preceding `tool_result`
/// when targeting Gemini 4 models to prevent `MALFORMED_RESPONSE` stream failures.
pub fn user_message_for_model(
    content: Value,
    uuid: Option<&str>,
    priority: Option<&str>,
    model_id: Option<&str>,
) -> Value {
    // Claude dispatches slash commands from the final text block. Keep a pasted path
    // byte-for-byte in an earlier block. A single block alone is still command eligible.
    // Native skill dispatch already constructs its own final command block.
    let is_path = |text: &str| text.starts_with('/') && !crate::catalog::is_slash_command(text);
    let content = match content {
        Value::String(text) if is_path(&text) => json!([
            {"type": "text", "text": text}, {"type": "text", "text": ""}
        ]),
        Value::Array(mut blocks)
            if blocks
                .iter()
                .rev()
                .find(|block| block["type"] == "text")
                .and_then(|block| block["text"].as_str())
                .is_some_and(is_path) =>
        {
            blocks.push(json!({"type": "text", "text": ""}));
            Value::Array(blocks)
        }
        other => other,
    };
    let content = crate::gemini_wire::fold_trailing_user_text_in_blocks(content, model_id);
    let mut frame = Map::new();
    frame.insert("type".into(), json!("user"));
    frame.insert(
        "message".into(),
        json!({"role": "user", "content": content}),
    );
    frame.insert("parent_tool_use_id".into(), Value::Null);
    if let Some(priority) = priority {
        frame.insert("priority".into(), json!(priority));
    }
    if let Some(uuid) = uuid {
        frame.insert("uuid".into(), json!(uuid));
    }
    Value::Object(frame)
}

/// v1 `claudeEchoedPromptUuids` (`ClaudePromptFrames.ts:32-39`).
pub fn echoed_prompt_uuids(message: &Value) -> Vec<String> {
    if let Some(uuids) = message.get("user_message_uuids").and_then(Value::as_array) {
        return uuids
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    str_field(message, "user_message_uuid")
        .into_iter()
        .collect()
}

/// `parent_tool_use_id` of an assistant/user/stream frame; `None` for root frames.
pub fn parent_tool_use_id(message: &Value) -> Option<&str> {
    message.get("parent_tool_use_id").and_then(Value::as_str)
}

/// Detail level for Claude Code's `get_context_usage` control request
/// (`@anthropic-ai/claude-agent-sdk` `detail?: 'summary' | 'full'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextUsageDetail {
    Summary,
    Full,
}

impl ContextUsageDetail {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Full => "full",
        }
    }
}

/// Non-chat `control_request` body for `stop_task` (public Claude `2.1.337` / SDK `0.3.337`).
pub fn stop_task_request(task_id: &str) -> Value {
    json!({"subtype": "stop_task", "task_id": task_id})
}

/// `control_request` body for `get_task_output` (public Claude SDK `0.3.358`).
pub fn get_task_output_request(task_id: &str) -> Value {
    json!({"subtype": "get_task_output", "task_id": task_id})
}

/// `control_request` body for `apply_flag_settings` (Agent SDK `Query.applyFlagSettings`): merges
/// `settings` into the flag layer of the live session; null clears a key.
pub fn apply_flag_settings_request(settings: Map<String, Value>) -> Value {
    json!({"subtype": "apply_flag_settings", "settings": settings})
}

/// Non-chat `control_request` body for `rewind_files` (public Claude `2.1.337` / SDK `0.3.337`).
pub fn rewind_files_request(user_message_id: &str, dry_run: Option<bool>) -> Value {
    let mut map = Map::new();
    map.insert("subtype".into(), json!("rewind_files"));
    map.insert("user_message_id".into(), json!(user_message_id));
    if let Some(dry_run) = dry_run {
        map.insert("dry_run".into(), json!(dry_run));
    }
    Value::Object(map)
}

/// Non-chat `control_request` body for `get_context_usage` (public Claude `2.1.337` / SDK `0.3.337`).
pub fn get_context_usage_request(detail: Option<ContextUsageDetail>) -> Value {
    let mut map = Map::new();
    map.insert("subtype".into(), json!("get_context_usage"));
    if let Some(detail) = detail {
        map.insert("detail".into(), json!(detail.as_str()));
    }
    Value::Object(map)
}

/// Non-chat `control_request` body for `set_proactivity_level` (undocumented internal Claude
/// `2.1.337` CLI extension; absent from published `@anthropic-ai/claude-agent-sdk@0.3.337`).
pub fn set_proactivity_level_request(level: &str, offer_bypass: Option<bool>) -> Value {
    let mut map = Map::new();
    map.insert("subtype".into(), json!("set_proactivity_level"));
    map.insert("level".into(), json!(level));
    if let Some(offer_bypass) = offer_bypass {
        map.insert("offer_bypass".into(), json!(offer_bypass));
    }
    Value::Object(map)
}
