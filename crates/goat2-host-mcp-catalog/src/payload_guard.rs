//! Depth-32 nested image stripping and 200-key cap guard for MCP JSON payloads
//! (PRD Part 2-03 §1.1, split from `sanitizer.rs`).

use serde_json::{Map, Value, json};

/// Maximum JSON nesting depth allowed when sanitizing MCP payloads.
pub const MAX_NESTING_DEPTH: usize = 32;
/// Maximum keys allowed per JSON object when sanitizing MCP payloads.
pub const MAX_OBJECT_KEYS: usize = 200;
/// Maximum total JSON nodes visited while sanitizing MCP payloads.
pub const MAX_PAYLOAD_NODES: usize = 65_536;

/// Options controlling [`sanitize_mcp_payload_with_options`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PayloadSanitizeOptions {
    pub max_depth: usize,
    pub max_keys: usize,
    pub max_nodes: usize,
    /// When `true` (default), top-level MCP `content[i]` image blocks are preserved untouched.
    pub preserve_top_level_mcp_content: bool,
}

impl Default for PayloadSanitizeOptions {
    fn default() -> Self {
        Self {
            max_depth: MAX_NESTING_DEPTH,
            max_keys: MAX_OBJECT_KEYS,
            max_nodes: MAX_PAYLOAD_NODES,
            preserve_top_level_mcp_content: true,
        }
    }
}

/// Result of [`sanitize_mcp_payload`].
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadSanitizeReport {
    pub value: Value,
    pub stripped_images: usize,
    pub truncated_keys: usize,
    pub truncated_depth: usize,
}

/// Sanitizes an MCP JSON payload: strips nested image data up to depth 32 and caps objects at 200 keys.
pub fn sanitize_mcp_payload(value: Value) -> PayloadSanitizeReport {
    sanitize_mcp_payload_with_options(value, PayloadSanitizeOptions::default())
}

/// Sanitizes an MCP JSON payload with explicit limits.
pub fn sanitize_mcp_payload_with_options(
    value: Value,
    opts: PayloadSanitizeOptions,
) -> PayloadSanitizeReport {
    let mut state = PayloadState {
        opts,
        nodes_visited: 0,
        stripped_images: 0,
        truncated_keys: 0,
        truncated_depth: 0,
    };
    let sanitized = sanitize_payload_value(value, 0, false, &mut state);
    PayloadSanitizeReport {
        value: sanitized,
        stripped_images: state.stripped_images,
        truncated_keys: state.truncated_keys,
        truncated_depth: state.truncated_depth,
    }
}

struct PayloadState {
    opts: PayloadSanitizeOptions,
    nodes_visited: usize,
    stripped_images: usize,
    truncated_keys: usize,
    truncated_depth: usize,
}

fn is_non_empty_str(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|s| !s.is_empty())
}

fn is_image_data_uri(s: &str) -> bool {
    s.trim_start()
        .get(..11)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:image/"))
}

fn is_image_mime(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|s| {
        s.trim_start()
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
    })
}

fn is_image_payload_object(obj: &Map<String, Value>) -> bool {
    let kind = obj.get("type").and_then(Value::as_str);
    if kind == Some("image") {
        let has_data = is_non_empty_str(obj.get("data"))
            || is_non_empty_str(obj.get("blob"))
            || obj
                .get("source")
                .and_then(Value::as_object)
                .is_some_and(|src| is_non_empty_str(src.get("data")))
            || obj
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(is_image_data_uri);
        return has_data;
    }
    if kind == Some("image_url") {
        let has_uri = obj
            .get("image_url")
            .and_then(Value::as_str)
            .is_some_and(is_image_data_uri)
            || obj
                .get("image_url")
                .and_then(Value::as_object)
                .and_then(|u| u.get("url"))
                .and_then(Value::as_str)
                .is_some_and(is_image_data_uri);
        return has_uri;
    }
    let has_image_mime = is_image_mime(obj.get("mimeType")) || is_image_mime(obj.get("media_type"));
    has_image_mime && (is_non_empty_str(obj.get("data")) || is_non_empty_str(obj.get("blob")))
}

/// Fields of a top-level MCP content item that hold the item's own media payload. Only these keep
/// the item's preserved status; an image nested anywhere else in the item is stripped.
const MEDIA_PAYLOAD_FIELDS: &[&str] = &["data", "blob", "source", "url", "image_url", "resource"];

/// A top-level MCP content item that is itself an image: an `image` block, or an embedded
/// `resource` whose contents are an image.
fn is_top_level_image_item(obj: &Map<String, Value>) -> bool {
    match obj.get("type").and_then(Value::as_str) {
        Some("image") => true,
        Some("resource") => obj
            .get("resource")
            .and_then(Value::as_object)
            .is_some_and(|resource| is_image_mime(resource.get("mimeType"))),
        _ => false,
    }
}

fn sanitize_payload_value(
    value: Value,
    depth: usize,
    is_top_level_mcp_content_item: bool,
    state: &mut PayloadState,
) -> Value {
    state.nodes_visited = state.nodes_visited.saturating_add(1);
    if state.nodes_visited > state.opts.max_nodes {
        state.truncated_depth = state.truncated_depth.saturating_add(1);
        return Value::String("[truncated: node budget exceeded]".to_owned());
    }

    match value {
        Value::String(s) => {
            if !is_top_level_mcp_content_item && is_image_data_uri(&s) {
                state.stripped_images = state.stripped_images.saturating_add(1);
                Value::String("[nested image stripped]".to_owned())
            } else {
                Value::String(s)
            }
        }
        Value::Object(map) => {
            if depth >= state.opts.max_depth {
                state.truncated_depth = state.truncated_depth.saturating_add(1);
                return Value::String("[truncated: max depth exceeded]".to_owned());
            }
            if !is_top_level_mcp_content_item && is_image_payload_object(&map) {
                state.stripped_images = state.stripped_images.saturating_add(1);
                return json!({
                    "text": "[nested image stripped]",
                    "type": "text"
                });
            }
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            if entries.len() > state.opts.max_keys {
                state.truncated_keys = state
                    .truncated_keys
                    .saturating_add(entries.len() - state.opts.max_keys);
                entries.truncate(state.opts.max_keys);
            }
            let mut out = Map::with_capacity(entries.len());
            for (k, v) in entries {
                let is_mcp_content_array =
                    depth == 0 && state.opts.preserve_top_level_mcp_content && k == "content";
                let keeps_payload =
                    is_top_level_mcp_content_item && MEDIA_PAYLOAD_FIELDS.contains(&k.as_str());
                let sanitized_v = if is_mcp_content_array && v.is_array() {
                    sanitize_top_level_mcp_content_array(v, depth + 1, state)
                } else {
                    sanitize_payload_value(v, depth + 1, keeps_payload, state)
                };
                out.insert(k, sanitized_v);
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            if depth >= state.opts.max_depth {
                state.truncated_depth = state.truncated_depth.saturating_add(1);
                return Value::String("[truncated: max depth exceeded]".to_owned());
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(sanitize_payload_value(item, depth + 1, false, state));
            }
            Value::Array(out)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => value,
    }
}

fn sanitize_top_level_mcp_content_array(
    value: Value,
    depth: usize,
    state: &mut PayloadState,
) -> Value {
    let Value::Array(items) = value else {
        return sanitize_payload_value(value, depth, false, state);
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let is_top_image = item.as_object().is_some_and(is_top_level_image_item);
        out.push(sanitize_payload_value(item, depth + 1, is_top_image, state));
    }
    Value::Array(out)
}
