//! Sizing observations and page reads to the cell's return budget, with deterministic
//! `<= 14,000`-char compressed snapshot truncation and UTF-8/JSON-byte truncation helpers.

use super::*;

/// Deterministic character cap for compressed accessibility/DOM snapshots returned by `tab.observe()`.
pub(super) const COMPRESSED_SNAPSHOT_MAX_CHARS: usize = 14_000;

/// Byte headroom reserved when truncating so updating `omittedNodes` and pushing a cap omission
/// entry (`{"kind":"cap","count":N}`) never pushes a tight payload over `max_bytes`.
const OMITTED_META_HEADROOM_BYTES: usize = 40;

pub(super) fn safe_observe_total_chars(return_bytes: usize) -> u32 {
    // Divide by 3 to budget for 3-byte UTF-8 (CJK), JSON escaping, and element ref overhead,
    // capped at COMPRESSED_SNAPSHOT_MAX_CHARS (14,000) so snapshots stay compact and deterministic.
    let proportional = u32::try_from(return_bytes / 3).unwrap_or(u32::MAX);
    proportional.clamp(1, COMPRESSED_SNAPSHOT_MAX_CHARS as u32)
}

pub(super) fn safe_read_page_max_chars(return_bytes: usize) -> u32 {
    // Reserve envelope headroom and divide by 4 to account for 3-byte CJK, 4-byte emoji,
    // and JSON escape expansion before host-side UTF-8 truncation acts as backstop.
    let proportional = u32::try_from(return_bytes.saturating_sub(512) / 4).unwrap_or(u32::MAX);
    proportional.clamp(1, MAX_OBSERVE_TOTAL_CHARS)
}

pub(super) fn exceeds_snapshot_char_cap(obs: &Value) -> bool {
    obs.get("indexedText")
        .and_then(Value::as_str)
        .is_some_and(|s| s.chars().count() > COMPRESSED_SNAPSHOT_MAX_CHARS)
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
    truncate_str_to_json_bytes_and_chars(s, max_json_bytes, usize::MAX, marker)
}

/// Single-pass UTF-8 truncation guaranteeing BOTH `json_str_bytes(&out) <= max_json_bytes`
/// AND `out.chars().count() <= max_chars`, appending `marker` when both budgets allow.
pub(super) fn truncate_str_to_json_bytes_and_chars(
    s: &str,
    max_json_bytes: usize,
    max_chars: usize,
    marker: &str,
) -> Option<String> {
    if json_str_bytes(s) <= max_json_bytes && s.chars().count() <= max_chars {
        return None;
    }
    let content_budget = max_json_bytes.saturating_sub(2);
    let marker_bytes: usize = marker.chars().map(json_char_bytes).sum();
    let marker_chars = marker.chars().count();
    let append_marker = content_budget >= marker_bytes && max_chars >= marker_chars;
    let prefix_byte_budget = if append_marker {
        content_budget - marker_bytes
    } else {
        content_budget
    };
    let prefix_char_budget = if append_marker {
        max_chars - marker_chars
    } else {
        max_chars
    };
    let mut used_bytes = 0usize;
    let mut cut_at = 0usize;
    for (used_chars, (idx, ch)) in s.char_indices().enumerate() {
        let need = json_char_bytes(ch);
        if used_bytes + need > prefix_byte_budget || used_chars + 1 > prefix_char_budget {
            break;
        }
        used_bytes += need;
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
    let added = dropped as u64;
    // Update scalar `omittedNodes` independently first (only 1..4 extra bytes, guarded by max_bytes).
    let prev_omitted_nodes = obs.get("omittedNodes").cloned();
    let prev_count = prev_omitted_nodes
        .as_ref()
        .and_then(Value::as_u64)
        .unwrap_or(0);
    obs["omittedNodes"] = json!(prev_count.saturating_add(added));
    if json_byte_len(obs) > max_bytes {
        if let Some(prev) = prev_omitted_nodes {
            obs["omittedNodes"] = prev;
        } else if let Some(obj) = obs.as_object_mut() {
            obj.remove("omittedNodes");
        }
    }

    let Some(omitted) = obs.get("omitted").cloned() else {
        return;
    };
    let Some(mut entries) = omitted.as_array().cloned() else {
        return;
    };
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

/// Shrinks an observation JSON payload in place so BOTH:
/// 1. `obs["indexedText"].chars().count() <= COMPRESSED_SNAPSHOT_MAX_CHARS` (14,000), AND
/// 2. serialized JSON byte length `<= max_bytes`.
///
/// Slices any trimmed strings on valid UTF-8 char boundaries, sets `truncated = true`,
/// preserves pre-truncation `totalChars`, and updates `omittedNodes` / `omitted`.
/// Returns `false` only if even the minimal envelope cannot fit within `max_bytes`.
pub(super) fn truncate_observation_to_fit(
    obs: &mut Value,
    lines: &[String],
    max_bytes: usize,
) -> bool {
    let over_bytes = json_byte_len(obs) > max_bytes;
    let over_chars = exceeds_snapshot_char_cap(obs);
    if !over_bytes && !over_chars {
        return true;
    }

    // Preserve pre-truncation `totalChars` before mutating `indexedText`.
    let current_text_chars = obs
        .get("indexedText")
        .and_then(Value::as_str)
        .map_or(0, |s| s.chars().count() as u64);
    let lines_total_chars = if lines.is_empty() {
        0u64
    } else {
        lines.iter().map(|l| l.chars().count() as u64).sum::<u64>()
            + (lines.len().saturating_sub(1) as u64)
    };
    let prev_total_chars = obs.get("totalChars").and_then(Value::as_u64).unwrap_or(0);
    obs["totalChars"] = json!(
        prev_total_chars
            .max(current_text_chars)
            .max(lines_total_chars)
    );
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

    let joined_all = lines.join("\n");
    obs["elements"] = Value::Array(elements.clone());
    obs["indexedText"] = Value::String(joined_all);
    if json_byte_len(obs) <= max_bytes && !exceeds_snapshot_char_cap(obs) {
        try_record_dropped_elements(obs, dropped_tail, max_bytes);
        return true;
    }

    let marker_chars = OBSERVATION_TRUNCATION_MARKER.chars().count();
    let marker_with_nl_chars = marker_chars + 1;
    let marker_bytes: usize = OBSERVATION_TRUNCATION_MARKER
        .chars()
        .map(json_char_bytes)
        .sum();
    let effective_byte_cap = max_bytes.saturating_sub(OMITTED_META_HEADROOM_BYTES);

    // Binary search for the largest whole prefix `k` of (elements, lines) that fits BOTH
    // the 14,000-char compressed snapshot cap (leaving room for `\n…[truncated]` when `mid < count`)
    // AND `max_bytes`.
    let mut lo = 0usize;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let candidate_text = lines[..mid].join("\n");
        let char_budget = if mid < count {
            COMPRESSED_SNAPSHOT_MAX_CHARS.saturating_sub(marker_with_nl_chars)
        } else {
            COMPRESSED_SNAPSHOT_MAX_CHARS
        };
        if candidate_text.chars().count() > char_budget {
            hi = mid - 1;
            continue;
        }
        obs["elements"] = Value::Array(elements[..mid].to_vec());
        obs["indexedText"] = Value::String(candidate_text);
        let byte_limit = if mid < count {
            effective_byte_cap
        } else {
            max_bytes
        };
        if json_byte_len(obs) <= byte_limit {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let k = lo;
    let prev_text = lines[..k].join("\n");
    let prev_chars = prev_text.chars().count();

    // If the next element's text pushed us over (for example, a large article or CJK text block),
    // try keeping that element and truncating `indexedText` on a UTF-8 char boundary when BOTH
    // byte headroom and char headroom leave meaningful room beyond `prev_text`.
    if k < count {
        obs["elements"] = Value::Array(elements[..=k].to_vec());
        obs["indexedText"] = Value::String(String::new());
        let base_with_next = json_byte_len(obs);
        let byte_cap_for_next = if dropped_tail + (count - (k + 1)) > 0 {
            effective_byte_cap
        } else {
            max_bytes
        };
        if base_with_next <= byte_cap_for_next {
            let avail_text_bytes = (byte_cap_for_next - base_with_next) + 2;
            let min_useful_bytes = if k == 0 {
                2
            } else {
                json_str_bytes(&prev_text) + 2 + marker_bytes + 16
            };
            let min_useful_chars = if k == 0 {
                marker_chars + 1
            } else {
                prev_chars + 1 + marker_chars + 16
            };
            if avail_text_bytes >= min_useful_bytes
                && COMPRESSED_SNAPSHOT_MAX_CHARS >= min_useful_chars
            {
                let candidate = lines[..=k].join("\n");
                if let Some(fitted) = truncate_str_to_json_bytes_and_chars(
                    &candidate,
                    avail_text_bytes,
                    COMPRESSED_SNAPSHOT_MAX_CHARS,
                    OBSERVATION_TRUNCATION_MARKER,
                ) {
                    obs["indexedText"] = Value::String(fitted);
                    if json_byte_len(obs) <= max_bytes && !exceeds_snapshot_char_cap(obs) {
                        try_record_dropped_elements(
                            obs,
                            dropped_tail + (count - (k + 1)),
                            max_bytes,
                        );
                        return true;
                    }
                }
            }
        }
    }

    // Otherwise keep the `k` whole elements and append a truncation marker when both byte & char
    // budgets permit, strictly guaranteeing `chars().count() <= COMPRESSED_SNAPSHOT_MAX_CHARS`.
    obs["elements"] = Value::Array(elements[..k].to_vec());
    obs["indexedText"] = Value::String(String::new());
    let base_k = json_byte_len(obs);
    if base_k > max_bytes {
        return false;
    }
    let dropped_here = dropped_tail + (count - k);
    let target_total_bytes = if dropped_here > 0 && base_k <= effective_byte_cap {
        effective_byte_cap
    } else {
        max_bytes
    };
    let avail_text_bytes = (target_total_bytes - base_k) + 2;
    let with_marker = if prev_text.is_empty() {
        OBSERVATION_TRUNCATION_MARKER.to_owned()
    } else {
        format!("{prev_text}\n{OBSERVATION_TRUNCATION_MARKER}")
    };
    let final_text = if json_str_bytes(&with_marker) <= avail_text_bytes
        && with_marker.chars().count() <= COMPRESSED_SNAPSHOT_MAX_CHARS
    {
        with_marker
    } else if json_str_bytes(&prev_text) <= avail_text_bytes
        && prev_text.chars().count() <= COMPRESSED_SNAPSHOT_MAX_CHARS
    {
        prev_text
    } else {
        truncate_str_to_json_bytes_and_chars(
            &prev_text,
            avail_text_bytes,
            COMPRESSED_SNAPSHOT_MAX_CHARS,
            OBSERVATION_TRUNCATION_MARKER,
        )
        .unwrap_or(prev_text)
    };
    obs["indexedText"] = Value::String(final_text);
    if json_byte_len(obs) > max_bytes || exceeds_snapshot_char_cap(obs) {
        return false;
    }
    try_record_dropped_elements(obs, dropped_here, max_bytes);
    true
}
