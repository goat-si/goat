//! Wire folding for Gemini 4 models behind Anthropic/Claude-compatible transports.
//!
//! Gemini 4 rejects a bare trailing text part immediately after a tool response (`tool_result` /
//! `functionResponse`) with a `MALFORMED_RESPONSE` stream failure. When sending to a Gemini 4
//! model, fold trailing user text directly into the preceding `tool_result` block while leaving
//! all other models and non-trailing blocks untouched.

use serde_json::{Value, json};

const VENDOR_PREFIXES: &[&str] = &[
    "google/",
    "google.",
    "vertex/",
    "vertex.",
    "antigravity/",
    "antigravity.",
    "models/",
];

const GEMINI_4_PREFIXES: &[&str] = &["gemini-4", "gemini-helium", "gemini-pro-orchestrator"];

/// True when `model_id` names a Gemini 4 / Helium / Orchestrator model (with or without a vendor
/// prefix or effort/date suffix).
pub fn is_gemini_4_model(model_id: &str) -> bool {
    let mut id = model_id.trim().to_ascii_lowercase();
    if id.is_empty() {
        return false;
    }
    for prefix in VENDOR_PREFIXES {
        if let Some(rest) = id.strip_prefix(prefix) {
            id = rest.to_owned();
            break;
        }
    }
    GEMINI_4_PREFIXES.iter().any(|prefix| {
        id == *prefix
            || id
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with(['-', '.', '_', '@', '[', ':']))
    })
}

/// Fold trailing `"type": "text"` blocks directly following a `"type": "tool_result"` block into
/// that preceding `tool_result`'s `content` when targeting a Gemini 4 model.
pub fn fold_trailing_user_text_in_blocks(content: Value, model_id: Option<&str>) -> Value {
    if !model_id.is_some_and(is_gemini_4_model) {
        return content;
    }
    let Value::Array(blocks) = content else {
        return content;
    };
    let mut out: Vec<Value> = Vec::with_capacity(blocks.len());
    let mut last_was_tool_result = false;
    for block in blocks {
        let kind = block.get("type").and_then(Value::as_str);
        if kind == Some("tool_result") {
            out.push(block);
            last_was_tool_result = true;
            continue;
        }
        if last_was_tool_result && kind == Some("text") {
            let trailing = block
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !trailing.trim().is_empty()
                && let Some(prev) = out.last_mut()
            {
                append_text_to_tool_result(prev, trailing);
            }
            // Drop the bare trailing text block even when empty/whitespace so no bare text part
            // remains immediately after `tool_result`.
            continue;
        }
        last_was_tool_result = false;
        out.push(block);
    }
    Value::Array(out)
}

/// Fold trailing user text into the preceding `tool_result` across both intra-message content
/// blocks and adjacent `user` messages when targeting a Gemini 4 model.
pub fn fold_trailing_user_text_in_messages(
    messages: Vec<Value>,
    model_id: Option<&str>,
) -> Vec<Value> {
    if !model_id.is_some_and(is_gemini_4_model) {
        return messages;
    }
    let mut out: Vec<Value> = Vec::with_capacity(messages.len());
    for mut msg in messages {
        let is_user = msg.get("role").and_then(Value::as_str) == Some("user");
        if !is_user {
            out.push(msg);
            continue;
        }
        if let Some(content) = msg.get_mut("content").map(Value::take) {
            msg["content"] = fold_trailing_user_text_in_blocks(content, model_id);
        }
        if let Some(trailing_texts) = extract_pure_text_user_message(&msg)
            && let Some(prev_tool_result) = out.last_mut().and_then(trailing_tool_result_mut)
        {
            for text in trailing_texts {
                if !text.trim().is_empty() {
                    append_text_to_tool_result(prev_tool_result, &text);
                }
            }
            continue;
        }
        out.push(msg);
    }
    out
}

fn trailing_tool_result_mut(message: &mut Value) -> Option<&mut Value> {
    if message.get("role").and_then(Value::as_str) != Some("user") {
        return None;
    }
    let blocks = message.get_mut("content")?.as_array_mut()?;
    let last = blocks.last_mut()?;
    (last.get("type").and_then(Value::as_str) == Some("tool_result")).then_some(last)
}

fn extract_pure_text_user_message(message: &Value) -> Option<Vec<String>> {
    match message.get("content")? {
        Value::String(text) => Some(vec![text.clone()]),
        Value::Array(blocks) if !blocks.is_empty() => {
            if blocks
                .iter()
                .all(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            {
                Some(
                    blocks
                        .iter()
                        .filter_map(|b| b.get("text").and_then(Value::as_str).map(str::to_owned))
                        .collect(),
                )
            } else {
                None
            }
        }
        _ => None,
    }
}

fn append_text_to_tool_result(tool_result: &mut Value, trailing_text: &str) {
    let Some(obj) = tool_result.as_object_mut() else {
        return;
    };
    match obj.get_mut("content") {
        Some(Value::String(existing)) => {
            if existing.is_empty() {
                existing.push_str(trailing_text);
            } else {
                existing.push_str("\n\n");
                existing.push_str(trailing_text);
            }
        }
        Some(Value::Array(parts)) => {
            parts.push(json!({"type": "text", "text": trailing_text}));
        }
        Some(Value::Null) | None => {
            obj.insert(
                "content".to_owned(),
                Value::String(trailing_text.to_owned()),
            );
        }
        Some(other) => {
            let existing = other.take();
            obj.insert(
                "content".to_owned(),
                json!([
                    existing,
                    {"type": "text", "text": trailing_text}
                ]),
            );
        }
    }
}
