//! The `cursor-agent` print-mode wire: one JSON object per stdout line
//! (`cursor-agent -p --output-format stream-json --stream-partial-output`).
//!
//! Clean-room from Cursor's public CLI documentation (output format reference) and published
//! examples; no Cursor code was read. The record shapes this parser accepts:
//!
//! - `{"type":"system","subtype":"init","session_id","model","cwd","permissionMode","apiKeySource"}`
//!   opens a run; `session_id` is the chat id later runs pass to `--resume`.
//! - `{"type":"user","message":{..}}` echoes the prompt (ignored).
//! - `{"type":"assistant","message":{"content":[{"type":"text","text"}]},"timestamp_ms"?,"model_call_id"?}`:
//!   with `--stream-partial-output` only records with `timestamp_ms` and without `model_call_id` are
//!   new text; the others repeat text already streamed ([WireEvent::AssistantBuffered]).
//! - `{"type":"thinking","subtype":"delta"|"completed","text"?}` is reasoning.
//! - `{"type":"tool_call","subtype":"started"|"completed","call_id","tool_call":{"<kind>ToolCall":{"args","result"?}}}`
//!   where the kind is `readToolCall`, `shellToolCall`, ... or `function` (`{"name","arguments"}`). A
//!   completed record carries the result either inside the tool (`"result":{"success":{..}}`) or at the
//!   top level (`"result":{"success":true,"<kind>ToolCall":{..}}`); both are accepted.
//! - `{"type":"result","subtype":"success"|..,"is_error","result","session_id","request_id"?,"duration_ms"?,"usage"?}`
//!   ends the run.
//!
//! Anything else is [WireEvent::Unknown]: a newer CLI may add record types, and a driver must not
//! fail a turn on one.

use serde_json::{Map, Value};

/// One parsed stdout record.
#[derive(Debug, Clone, PartialEq)]
pub enum WireEvent {
    /// The run started. `session_id` is the Cursor chat id.
    SystemInit(SystemInit),
    /// The prompt echo.
    User,
    /// New assistant text (a streamed delta).
    AssistantDelta { text: String },
    /// Assistant text that repeats what deltas already carried (a buffered or final message).
    AssistantBuffered { text: String },
    /// New reasoning text.
    ThinkingDelta { text: String },
    /// The current reasoning block ended.
    ThinkingCompleted,
    /// A tool call began.
    ToolStarted(ToolCall),
    /// A tool call finished; [ToolCall::result] is set when the record carried one.
    ToolCompleted(ToolCall),
    /// The run ended.
    Result(ResultEvent),
    /// `{"type":"error"}` (a CLI build that reports a fatal error this way before exiting).
    Error { message: String },
    /// A record type this parser does not know; carried by name only.
    Unknown { kind: String },
}

/// The run's opening record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemInit {
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub permission_mode: Option<String>,
    pub api_key_source: Option<String>,
}

/// A tool call, normalized across the two result placements.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub call_id: String,
    /// The wire key (`shellToolCall`, `readToolCall`, `function`, ...).
    pub wire_kind: String,
    /// The tool's short name: the wire key without `ToolCall` (`shell`, `read`, `edit`, `mcp`, ...), or
    /// the function's own name for `function` records.
    pub name: String,
    /// The tool's arguments (`function` arguments parsed from their JSON string when they are one).
    pub args: Value,
    pub result: Option<ToolResult>,
}

/// How a tool call ended, as the record says.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolResult {
    /// `success`: the success payload (an object, or `{}` when the record only said `true`).
    Success(Value),
    /// `error`, `failure` or `rejected`: a message when the payload had one, and the payload.
    Failure {
        message: Option<String>,
        value: Value,
    },
}

/// The final record of a run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResultEvent {
    pub subtype: String,
    pub is_error: bool,
    /// The whole final answer text.
    pub result: Option<String>,
    pub session_id: Option<String>,
    pub request_id: Option<String>,
    pub duration_ms: Option<u64>,
    pub usage: Option<WireUsage>,
    /// An error message the record carried (`error` string or `error.message`).
    pub error: Option<String>,
}

/// Token counts from `result.usage` (camelCase or snake_case keys).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WireUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

/// Why a stdout line is not a record.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    /// Blank line.
    #[error("empty line")]
    Empty,
    /// Not a JSON object (a CLI warning printed to stdout, a truncated line).
    #[error("not a JSON object")]
    NotJson,
    /// A JSON object without a string `type`.
    #[error("record without a type")]
    NoType,
    /// A known record type missing a field it cannot do without.
    #[error("malformed {0} record")]
    Malformed(&'static str),
}

/// Parse one stdout line.
pub fn parse_line(line: &str) -> Result<WireEvent, WireError> {
    let line = line.trim();
    if line.is_empty() {
        return Err(WireError::Empty);
    }
    let Ok(Value::Object(record)) = serde_json::from_str::<Value>(line) else {
        return Err(WireError::NotJson);
    };
    parse_record(&record)
}

/// Parse one decoded record.
pub fn parse_record(record: &Map<String, Value>) -> Result<WireEvent, WireError> {
    let kind = str_field(record, "type").ok_or(WireError::NoType)?;
    let subtype = str_field(record, "subtype");
    Ok(match kind {
        "system" if subtype == Some("init") => WireEvent::SystemInit(SystemInit {
            session_id: string_field(record, "session_id"),
            model: string_field(record, "model"),
            cwd: string_field(record, "cwd"),
            permission_mode: string_field(record, "permissionMode"),
            api_key_source: string_field(record, "apiKeySource"),
        }),
        "user" => WireEvent::User,
        "assistant" => {
            let text = message_text(record);
            if record.contains_key("timestamp_ms") && !record.contains_key("model_call_id") {
                WireEvent::AssistantDelta { text }
            } else {
                WireEvent::AssistantBuffered { text }
            }
        }
        "thinking" => match subtype {
            Some("completed") => WireEvent::ThinkingCompleted,
            _ => WireEvent::ThinkingDelta {
                text: string_field(record, "text").unwrap_or_default(),
            },
        },
        "tool_call" => match subtype {
            Some("started") => WireEvent::ToolStarted(tool_call(record)?),
            Some("completed") => WireEvent::ToolCompleted(tool_call(record)?),
            _ => WireEvent::Unknown {
                kind: "tool_call".into(),
            },
        },
        "result" => WireEvent::Result(result_event(record)),
        "error" => WireEvent::Error {
            message: error_text(record.get("error"))
                .or_else(|| string_field(record, "message"))
                .unwrap_or_else(|| "Cursor reported an error.".into()),
        },
        other => WireEvent::Unknown { kind: other.into() },
    })
}

fn str_field<'a>(record: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    record.get(key).and_then(Value::as_str)
}

fn string_field(record: &Map<String, Value>, key: &str) -> Option<String> {
    str_field(record, key).map(str::to_owned)
}

/// The text parts of `message.content` joined, or a string `message` / `text`.
fn message_text(record: &Map<String, Value>) -> String {
    match record.get("message") {
        Some(Value::Object(message)) => match message.get("content") {
            Some(Value::Array(parts)) => parts
                .iter()
                .filter(|part| {
                    part.get("type")
                        .and_then(Value::as_str)
                        .is_none_or(|kind| kind == "text")
                })
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect(),
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        },
        Some(Value::String(text)) => text.clone(),
        _ => string_field(record, "text").unwrap_or_default(),
    }
}

/// The one `<kind>` entry of `tool_call`, with its args and result normalized.
fn tool_call(record: &Map<String, Value>) -> Result<ToolCall, WireError> {
    let call_id = string_field(record, "call_id")
        .or_else(|| string_field(record, "callId"))
        .ok_or(WireError::Malformed("tool_call"))?;
    let Some(Value::Object(tool)) = record.get("tool_call") else {
        return Err(WireError::Malformed("tool_call"));
    };
    let Some((wire_kind, body)) = tool.iter().next() else {
        return Err(WireError::Malformed("tool_call"));
    };
    let body = body.as_object();
    let (name, args) = if wire_kind == "function" {
        let name = body
            .and_then(|b| b.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("function")
            .to_owned();
        let args = match body.and_then(|b| b.get("arguments")) {
            Some(Value::String(text)) => {
                serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.clone()))
            }
            Some(other) => other.clone(),
            None => Value::Object(Map::new()),
        };
        (name, args)
    } else {
        let name = wire_kind
            .strip_suffix("ToolCall")
            .unwrap_or(wire_kind)
            .to_owned();
        let args = body
            .and_then(|b| b.get("args"))
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
        (name, args)
    };
    let result = body
        .and_then(|b| b.get("result"))
        .and_then(inner_result)
        .or_else(|| {
            record
                .get("result")
                .and_then(|r| outer_result(r, wire_kind))
        });
    Ok(ToolCall {
        call_id,
        wire_kind: wire_kind.clone(),
        name,
        args,
        result,
    })
}

/// `{"success":{..}}` / `{"error":{..}}` / `{"rejected":{..}}` inside the tool body.
fn inner_result(value: &Value) -> Option<ToolResult> {
    let object = value.as_object()?;
    if let Some(success) = object.get("success") {
        return Some(ToolResult::Success(payload(success)));
    }
    for key in ["error", "failure", "rejected"] {
        if let Some(failure) = object.get(key) {
            return Some(ToolResult::Failure {
                message: error_text(Some(failure)),
                value: failure.clone(),
            });
        }
    }
    None
}

/// The top-level placement: `{"success":true|false,"<kind>":{..},"error"?}`, or the inner shape.
fn outer_result(value: &Value, wire_kind: &str) -> Option<ToolResult> {
    let object = value.as_object()?;
    match object.get("success") {
        Some(Value::Bool(ok)) => {
            let body = object
                .get(wire_kind)
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            if *ok {
                Some(ToolResult::Success(body))
            } else {
                Some(ToolResult::Failure {
                    message: error_text(object.get("error")).or_else(|| error_text(Some(&body))),
                    value: body,
                })
            }
        }
        _ => inner_result(value),
    }
}

fn payload(value: &Value) -> Value {
    match value {
        Value::Object(_) => value.clone(),
        _ => Value::Object(Map::new()),
    }
}

/// A message out of an error payload: a string, or `message` / `error` / `reason` inside an object.
fn error_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
        Value::Object(object) => ["message", "error", "reason", "errorMessage"]
            .iter()
            .find_map(|key| match object.get(*key) {
                Some(Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
                Some(nested @ Value::Object(_)) => error_text(Some(nested)),
                _ => None,
            }),
        _ => None,
    }
}

fn result_event(record: &Map<String, Value>) -> ResultEvent {
    ResultEvent {
        subtype: string_field(record, "subtype").unwrap_or_default(),
        is_error: record
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        result: string_field(record, "result"),
        session_id: string_field(record, "session_id"),
        request_id: string_field(record, "request_id"),
        duration_ms: record.get("duration_ms").and_then(Value::as_u64),
        usage: record.get("usage").and_then(Value::as_object).map(usage),
        error: error_text(record.get("error")),
    }
}

fn usage(object: &Map<String, Value>) -> WireUsage {
    let count = |camel: &str, snake: &str| {
        object
            .get(camel)
            .or_else(|| object.get(snake))
            .and_then(Value::as_u64)
    };
    WireUsage {
        input_tokens: count("inputTokens", "input_tokens"),
        output_tokens: count("outputTokens", "output_tokens"),
        cache_read_tokens: count("cacheReadTokens", "cache_read_tokens"),
        cache_write_tokens: count("cacheWriteTokens", "cache_write_tokens"),
        reasoning_tokens: count("reasoningTokens", "reasoning_tokens"),
    }
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
