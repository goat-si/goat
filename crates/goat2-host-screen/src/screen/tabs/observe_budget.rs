//! Sizing observations and page reads to the cell's return budget, with JSON-byte truncation helpers.

use super::*;

pub(super) fn safe_observe_total_chars(return_bytes: usize) -> u32 {
    // Divide by 3 to budget for 3-byte UTF-8 (CJK), JSON escaping, and element ref overhead,
    // capped at MAX_OBSERVE_TOTAL_CHARS so even large return budgets stay bounded.
    let proportional = u32::try_from(return_bytes / 3).unwrap_or(u32::MAX);
    proportional.clamp(1, MAX_OBSERVE_TOTAL_CHARS)
}

pub(super) fn safe_read_page_max_chars(return_bytes: usize) -> u32 {
    // Reserve envelope headroom and divide by 4 to account for 3-byte CJK, 4-byte emoji,
    // and JSON escape expansion before host-side UTF-8 truncation acts as backstop.
    let proportional = u32::try_from(return_bytes.saturating_sub(512) / 4).unwrap_or(u32::MAX);
    proportional.clamp(1, MAX_OBSERVE_TOTAL_CHARS)
}

pub(super) fn truncate_read_page_to_fit(value: &mut Value, max_bytes: usize) {
    if json_byte_len(value) <= max_bytes {
        return;
    }
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    obj.insert("truncated".to_owned(), Value::Bool(true));
    let Some(text_value) = obj.get("text").and_then(Value::as_str).map(str::to_owned) else {
        return;
    };
    obj.insert("text".to_owned(), Value::String(String::new()));
    let empty_bytes = json_byte_len(value);
    if empty_bytes >= max_bytes {
        return;
    }
    // Replacement budget includes the 2 JSON quotes around `""` already counted in `empty_bytes`.
    let text_json_budget = (max_bytes - empty_bytes) + 2;
    let truncated =
        truncate_str_to_json_bytes(&text_value, text_json_budget, OBSERVATION_TRUNCATION_MARKER)
            .unwrap_or(text_value);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("text".to_owned(), Value::String(truncated));
    }
}

pub(super) fn safe_observe_elements(return_bytes: usize) -> u32 {
    let proportional = u32::try_from(return_bytes / BYTES_PER_OBSERVE_ELEMENT).unwrap_or(u32::MAX);
    proportional.clamp(1, MAX_OBSERVE_ELEMENTS)
}

pub(super) fn parse_observe_limits(
    args: &Value,
    return_bytes: usize,
) -> Result<ScreenTabObserveLimits, ()> {
    let (req_elements, req_total_chars) = match args.get("limits") {
        None | Some(Value::Null) => (
            parse_u32_opt(args.get("elements"))?,
            parse_u32_opt(args.get("totalChars"))?,
        ),
        Some(Value::Object(obj)) => (
            parse_u32_opt(obj.get("elements"))?,
            parse_u32_opt(obj.get("totalChars"))?,
        ),
        Some(_) => return Err(()),
    };
    let max_total_chars = safe_observe_total_chars(return_bytes);
    let max_elements = safe_observe_elements(return_bytes);
    Ok(ScreenTabObserveLimits {
        elements: Some(req_elements.map_or(max_elements, |n| n.min(max_elements))),
        total_chars: Some(req_total_chars.map_or(max_total_chars, |n| n.min(max_total_chars))),
    })
}

pub(super) fn json_byte_len(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |b| b.len())
}

/// Exact serialized byte length of a single character inside a JSON string as emitted by `serde_json`.
pub(super) fn json_char_bytes(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\x08' | '\x0c' | '\n' | '\r' | '\t' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

/// Exact serialized byte length of `s` as a JSON string literal (including surrounding quotes).
pub(super) fn json_str_bytes(s: &str) -> usize {
    2 + s.chars().map(json_char_bytes).sum::<usize>()
}

/// Truncates `s` on a valid UTF-8 char boundary so its JSON-encoded representation (including
/// surrounding quotes) is at most `max_json_bytes`. Appends `marker` when room allows.
/// Returns `None` if `s` already fits within `max_json_bytes`.
pub(super) fn truncate_str_to_json_bytes(
    s: &str,
    max_json_bytes: usize,
    marker: &str,
) -> Option<String> {
    if json_str_bytes(s) <= max_json_bytes {
        return None;
    }
    let content_budget = max_json_bytes.saturating_sub(2);
    let marker_bytes: usize = marker.chars().map(json_char_bytes).sum();
    let (prefix_budget, append_marker) = if content_budget >= marker_bytes {
        (content_budget - marker_bytes, true)
    } else {
        (content_budget, false)
    };
    let mut used = 0usize;
    let mut cut_at = 0usize;
    for (idx, ch) in s.char_indices() {
        let need = json_char_bytes(ch);
        if used + need > prefix_budget {
            break;
        }
        used += need;
        cut_at = idx + ch.len_utf8();
    }
    let mut out = String::with_capacity(cut_at + if append_marker { marker.len() } else { 0 });
    out.push_str(&s[..cut_at]);
    if append_marker {
        out.push_str(marker);
    }
    Some(out)
}

pub(super) fn shrink_string_value(slot: &mut Value, max_json_bytes: usize) {
    if let Some(s) = slot.as_str()
        && let Some(short) =
            truncate_str_to_json_bytes(s, max_json_bytes, OBSERVATION_TRUNCATION_MARKER)
    {
        *slot = Value::String(short);
    }
}

pub(super) fn shrink_envelope_strings(obs: &mut Value, max_bytes: usize) {
    let env_size = json_byte_len(obs);
    if env_size > max_bytes / 2 {
        let dialog_cap = (max_bytes / 8).max(64);
        let title_cap = (max_bytes / 8).max(64);
        let url_cap = (max_bytes / 4).max(128);
        if let Some(dialog) = obs.get_mut("dialog").and_then(Value::as_object_mut)
            && let Some(msg) = dialog.get_mut("message")
        {
            shrink_string_value(msg, dialog_cap);
        }
        if let Some(title) = obs.get_mut("title") {
            shrink_string_value(title, title_cap);
        }
        if let Some(url) = obs.get_mut("url") {
            shrink_string_value(url, url_cap);
        }
    }
    if json_byte_len(obs) <= max_bytes {
        return;
    }
    for path in ["dialog_message", "title", "url"] {
        let cur_total = json_byte_len(obs);
        if cur_total <= max_bytes {
            break;
        }
        let excess = cur_total - max_bytes;
        let slot = match path {
            "dialog_message" => obs
                .get_mut("dialog")
                .and_then(Value::as_object_mut)
                .and_then(|d| d.get_mut("message")),
            "title" => obs.get_mut("title"),
            "url" => obs.get_mut("url"),
            _ => None,
        };
        if let Some(slot) = slot
            && let Some(s) = slot.as_str()
        {
            let target = json_str_bytes(s).saturating_sub(excess).max(2);
            shrink_string_value(slot, target);
        }
    }
}

pub(super) fn try_record_dropped_elements(obs: &mut Value, dropped: usize, max_bytes: usize) {
    if dropped == 0 {
        return;
    }
    let Some(omitted) = obs.get("omitted").cloned() else {
        return;
    };
    let Some(mut entries) = omitted.as_array().cloned() else {
        return;
    };
    let added = dropped as u64;
    if let Some(cap_entry) = entries
        .iter_mut()
        .find(|e| e.get("kind").and_then(Value::as_str) == Some("cap"))
    {
        let prev = cap_entry.get("count").and_then(Value::as_u64).unwrap_or(0);
        cap_entry["count"] = json!(prev.saturating_add(added));
    } else {
        entries.push(json!({"kind": "cap", "count": added}));
    }
    obs["omitted"] = Value::Array(entries);
    if json_byte_len(obs) > max_bytes {
        obs["omitted"] = omitted;
    }
}

/// Shrinks an observation JSON payload in place so its serialized size fits strictly within
/// `max_bytes`, slicing any trimmed strings on valid UTF-8 char boundaries and setting
/// `truncated = true`. Returns `false` only if even the minimal envelope cannot fit.
pub(super) fn truncate_observation_to_fit(
    obs: &mut Value,
    lines: &[String],
    max_bytes: usize,
) -> bool {
    if json_byte_len(obs) <= max_bytes {
        return true;
    }
    obs["truncated"] = json!(true);
    obs["complete"] = json!(false);

    let mut elements = obs
        .get_mut("elements")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    obs["indexedText"] = Value::String(String::new());

    shrink_envelope_strings(obs, max_bytes);
    if json_byte_len(obs) > max_bytes {
        return false;
    }

    // Compact duplicated `elements[i].name` and `elements[i].text` strings first; `indexedText` still carries the text.
    for entry in &mut elements {
        for field in ["name", "text"] {
            if let Some(val) = entry.get(field).and_then(Value::as_str)
                && let Some(short) = truncate_str_to_json_bytes(
                    val,
                    TRUNCATED_ELEMENT_NAME_MAX_JSON_BYTES,
                    OBSERVATION_TRUNCATION_MARKER,
                )
            {
                entry[field] = Value::String(short);
            }
        }
    }

    let count = elements.len().min(lines.len());
    let dropped_tail = elements.len().saturating_sub(count);
    elements.truncate(count);
    let lines = &lines[..count];

    obs["elements"] = Value::Array(elements.clone());
    obs["indexedText"] = Value::String(lines.join("\n"));
    if json_byte_len(obs) <= max_bytes {
        try_record_dropped_elements(obs, dropped_tail, max_bytes);
        return true;
    }

    // Binary search for the largest whole prefix `k` of (elements, lines) that fits within max_bytes.
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        obs["elements"] = Value::Array(elements[..mid].to_vec());
        obs["indexedText"] = Value::String(lines[..mid].join("\n"));
        if json_byte_len(obs) <= max_bytes {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let k = lo;
    let prev_text = lines[..k].join("\n");

    // If the next element's text pushed us over (for example, a large article or CJK text block),
    // try keeping that element and truncating `indexedText` on a UTF-8 char boundary.
    if k < count {
        obs["elements"] = Value::Array(elements[..=k].to_vec());
        obs["indexedText"] = Value::String(String::new());
        let base_with_next = json_byte_len(obs);
        if base_with_next <= max_bytes {
            let avail_text_bytes = (max_bytes - base_with_next) + 2;
            let marker_bytes: usize = OBSERVATION_TRUNCATION_MARKER
                .chars()
                .map(json_char_bytes)
                .sum();
            let min_useful = if k == 0 {
                2
            } else {
                json_str_bytes(&prev_text) + 2 + marker_bytes + 16
            };
            if avail_text_bytes >= min_useful {
                let candidate = lines[..=k].join("\n");
                let fitted = truncate_str_to_json_bytes(
                    &candidate,
                    avail_text_bytes,
                    OBSERVATION_TRUNCATION_MARKER,
                )
                .unwrap_or(candidate);
                obs["indexedText"] = Value::String(fitted);
                if json_byte_len(obs) <= max_bytes {
                    try_record_dropped_elements(obs, dropped_tail + (count - (k + 1)), max_bytes);
                    return true;
                }
            }
        }
    }

    // Otherwise keep the `k` whole elements and append a truncation marker when room permits.
    obs["elements"] = Value::Array(elements[..k].to_vec());
    obs["indexedText"] = Value::String(String::new());
    let base_k = json_byte_len(obs);
    if base_k > max_bytes {
        return false;
    }
    let avail_text_bytes = (max_bytes - base_k) + 2;
    let with_marker = if prev_text.is_empty() {
        OBSERVATION_TRUNCATION_MARKER.to_owned()
    } else {
        format!("{prev_text}\n{OBSERVATION_TRUNCATION_MARKER}")
    };
    let final_text = if json_str_bytes(&with_marker) <= avail_text_bytes {
        with_marker
    } else if json_str_bytes(&prev_text) <= avail_text_bytes {
        prev_text
    } else {
        truncate_str_to_json_bytes(&prev_text, avail_text_bytes, OBSERVATION_TRUNCATION_MARKER)
            .unwrap_or(prev_text)
    };
    obs["indexedText"] = Value::String(final_text);
    if json_byte_len(obs) > max_bytes {
        return false;
    }
    try_record_dropped_elements(obs, dropped_tail + (count - k), max_bytes);
    true
}
