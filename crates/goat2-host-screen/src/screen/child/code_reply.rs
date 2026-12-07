//! Fitting code-cell tool replies into the return budget: truncated reads and the too-large error.

use super::*;

pub(super) enum PreparedCodeReply {
    Value(Value),
    Error { error: Value, original: Value },
}

pub(super) fn utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(super) fn build_code_reply_too_large_error(
    original_bytes: usize,
    max_bytes: usize,
    effect_started: bool,
) -> Value {
    let full = json!({
        "code": "reply_too_large",
        "message": "The tool reply exceeded the code cell's returnBytes limit.",
        "effectStarted": effect_started,
        "safety": { "possibleCommit": effect_started },
        "detail": {
            "originalBytes": original_bytes,
            "maxBytes": max_bytes,
            "hint": format!(
                "Tool reply ({original_bytes} bytes) exceeded the code cell returnBytes limit ({max_bytes} bytes). Narrow the query or request fewer fields."
            ),
        },
        "limit": {
            "originalBytes": original_bytes,
            "maxBytes": max_bytes,
        },
    });
    if serde_json::to_vec(&full).is_ok_and(|bytes| bytes.len() <= max_bytes) {
        return full;
    }
    let without_detail = json!({
        "code": "reply_too_large",
        "message": "The tool reply exceeded the code cell's returnBytes limit.",
        "effectStarted": effect_started,
        "safety": { "possibleCommit": effect_started },
        "limit": {
            "originalBytes": original_bytes,
            "maxBytes": max_bytes,
        },
    });
    if serde_json::to_vec(&without_detail).is_ok_and(|bytes| bytes.len() <= max_bytes) {
        return without_detail;
    }
    json!({
        "code": "reply_too_large",
        "message": "The tool reply exceeded the code cell's returnBytes limit.",
        "effectStarted": effect_started,
        "safety": { "possibleCommit": effect_started },
    })
}

pub(super) fn fits_code_result_budget(candidate: &Value, max_return_bytes: usize) -> bool {
    serde_json::to_vec(&json!({"v": candidate})).is_ok_and(|bytes| bytes.len() <= max_return_bytes)
}

pub(super) fn truncate_code_read_reply(
    value: &Value,
    serialized: &str,
    max_return_bytes: usize,
) -> Option<Value> {
    let original_bytes = serialized.len();
    let value_budget = max_return_bytes.saturating_sub(RESULT_WRAPPER_BYTES);
    if value_budget == 0 {
        return None;
    }

    let paging = crate::api::envelope::extract_paging_metadata(value).map(Value::Object);
    let cursor_entries: Vec<(&str, Value)> = value
        .as_object()
        .map(|obj| {
            CODE_CURSOR_KEYS
                .iter()
                .filter_map(|&k| obj.get(k).filter(|v| !v.is_null()).map(|v| (k, v.clone())))
                .collect()
        })
        .unwrap_or_default();
    let hint = format!(
        "Tool reply ({original_bytes} bytes) exceeded the code cell returnBytes limit ({max_return_bytes} bytes). Narrow the query, request fewer items/fields, or paginate."
    );

    let build_candidate =
        |preview: Option<&str>, include_hint: bool, include_paging: bool, include_cursors: bool| {
            let mut map = serde_json::Map::new();
            map.insert("truncated".to_owned(), json!(true));
            map.insert("originalBytes".to_owned(), json!(original_bytes));
            map.insert("maxBytes".to_owned(), json!(max_return_bytes));
            if let Some(p) = preview {
                map.insert("preview".to_owned(), json!(p));
            }
            if include_hint {
                map.insert("hint".to_owned(), json!(hint));
            }
            if include_paging && let Some(ref p) = paging {
                map.insert("paging".to_owned(), p.clone());
            }
            if include_cursors {
                for (k, v) in &cursor_entries {
                    map.insert((*k).to_owned(), v.clone());
                }
            }
            Value::Object(map)
        };

    let mut preview_limit = CODE_TRUNCATED_PREVIEW_MAX_BYTES.min(value_budget / 2);
    while preview_limit > 0 {
        let preview = utf8_prefix(serialized, preview_limit);
        let candidate = build_candidate(Some(preview), true, true, true);
        if fits_code_result_budget(&candidate, max_return_bytes) {
            return Some(candidate);
        }
        preview_limit /= 2;
    }

    // Fallback 1: drop preview, keep hint + paging + cursor keys.
    let no_preview = build_candidate(None, true, true, true);
    if fits_code_result_budget(&no_preview, max_return_bytes) {
        return Some(no_preview);
    }

    // Fallback 2: drop paging, keep hint + cursor keys.
    let no_paging = build_candidate(None, true, false, true);
    if fits_code_result_budget(&no_paging, max_return_bytes) {
        return Some(no_paging);
    }

    // Fallback 3: bare envelope (+ cursor keys if they fit).
    if !cursor_entries.is_empty() {
        let bare_with_cursors = build_candidate(None, false, false, true);
        if fits_code_result_budget(&bare_with_cursors, max_return_bytes) {
            return Some(bare_with_cursors);
        }
    }

    let bare = build_candidate(None, false, false, false);
    if fits_code_result_budget(&bare, max_return_bytes) {
        return Some(bare);
    }

    None
}

pub(super) fn prepare_code_tool_reply(
    value: Value,
    is_read: bool,
    max_return_bytes: u32,
) -> PreparedCodeReply {
    let limit = max_return_bytes as usize;
    let Ok(raw) = serde_json::to_string(&value) else {
        let error = build_code_reply_too_large_error(usize::MAX, limit, !is_read);
        return PreparedCodeReply::Error {
            error,
            original: value,
        };
    };
    if raw.len().saturating_add(RESULT_WRAPPER_BYTES) <= limit {
        return PreparedCodeReply::Value(value);
    }
    if is_read && let Some(envelope) = truncate_code_read_reply(&value, &raw, limit) {
        return PreparedCodeReply::Value(envelope);
    }
    let error = build_code_reply_too_large_error(raw.len(), limit, !is_read);
    PreparedCodeReply::Error {
        error,
        original: value,
    }
}
