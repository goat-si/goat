//! Sizing observations and page reads to the cell's return budget, with deterministic
//! `<= 14,000`-char compressed snapshot truncation and UTF-8/JSON-byte truncation helpers.

use super::observation::under_scroll_line;
use super::*;
use std::collections::HashSet;

/// Deterministic character cap for compressed accessibility/DOM snapshots returned by `tab.observe()`.
pub(super) const COMPRESSED_SNAPSHOT_MAX_CHARS: usize = 14_000;

/// Byte headroom reserved when truncating so updating `omittedNodes` and pushing a cap omission
/// entry (`{"kind":"cap","count":N}`) never pushes a tight payload over `max_bytes`.
const OMITTED_META_HEADROOM_BYTES: usize = 40;

pub(super) fn safe_observe_total_chars(return_bytes: usize) -> u32 {
    // Divide by 3 to budget for 3-byte UTF-8 (CJK), JSON escaping, and element ref overhead. More than
    // COMPRESSED_SNAPSHOT_MAX_CHARS is asked for: the host makes that cut itself, so it still knows the rows
    // it left out and the next observation can be a diff.
    let proportional = u32::try_from(return_bytes / 3).unwrap_or(u32::MAX);
    proportional.clamp(1, MAX_OBSERVE_TOTAL_CHARS)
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
    // Both ends of the page, as much of them as fits once escaped.
    let mut room = max_bytes - empty_bytes;
    while room >= 64 {
        let Some(cut) = goat2_host_kit::output_spill::head_tail(&text_value, room) else {
            // Only its escapes made it too long.
            room = text_value.len().saturating_sub(1).min(room * 9 / 10);
            continue;
        };
        value["text"] = Value::String(cut.joined());
        if json_byte_len(value) <= max_bytes {
            return;
        }
        room = room * 9 / 10;
    }
    value["text"] = Value::String(
        truncate_str_to_json_bytes(
            &text_value,
            max_bytes - empty_bytes + 2,
            OBSERVATION_TRUNCATION_MARKER,
        )
        .unwrap_or(text_value),
    );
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

/// Fits a built observation into the reply. A diff that is too large becomes the full observation, which is cut
/// if it is too large itself. The snapshot learns which rows the agent is shown, so the next diff can build on
/// a cut observation. Returns whether part of the page's text was left out of a full observation.
pub(super) fn fit_built_observation(
    obs: &mut Value,
    built: &mut BuiltObservation,
    max_bytes: usize,
) -> bool {
    let scroll_line = built.snapshot.scroll_line.clone();
    if obs["mode"] == "diff" {
        let counted =
            ["truncated", "complete", "omitted", "omittedNodes"].map(|key| (key, obs[key].clone()));
        if built.hidden_rows > 0 {
            obs["truncated"] = json!(true);
            obs["complete"] = json!(false);
            try_record_dropped_elements(obs, built.hidden_rows, usize::MAX);
        }
        if json_byte_len(obs) <= max_bytes && !exceeds_snapshot_char_cap(obs) {
            return false;
        }
        // Fall back to full mode before truncating so the rows match `elements`.
        for (key, value) in counted {
            obs[key] = value;
        }
        obs["mode"] = json!("full");
        if let Some(obj) = obs.as_object_mut() {
            obj.remove("baseObservationId");
            obj.remove("deltaOnly");
            obj.remove("removedIndices");
            obj.remove("elementOrder");
        }
        let prev_total = obs.get("totalChars").and_then(Value::as_u64).unwrap_or(0);
        obs["totalChars"] = json!(prev_total.max(built.text.chars().count() as u64));
        obs["elements"] = Value::Array(std::mem::take(&mut built.full_elements));
        obs["resetReason"] = json!("budget");
        obs["indexedText"] = json!(under_scroll_line(scroll_line.as_deref(), &built.text));
    }
    let text = built.text.clone();
    let lines: Vec<&str> = built.rows.iter().map(|row| &text[row.clone()]).collect();
    let _ = truncate_observation_to_fit(obs, scroll_line.as_deref(), &lines, max_bytes);
    let shown = shown_numbers(obs);
    let shown_text = obs["indexedText"].as_str().unwrap_or_default();
    let snapshot = &mut built.snapshot;
    if !snapshot.truncated {
        for row in &mut snapshot.rows {
            row.shown = shown.contains(&row.index);
        }
        for row in &mut snapshot.partial_rows {
            row.shown = shown.contains(&row.index);
        }
        // Nothing to build a diff on.
        snapshot.truncated = !lines.is_empty() && shown.is_empty();
    }
    if snapshot.truncated {
        snapshot.rows.clear();
        snapshot.partial_rows.clear();
        snapshot.text = Arc::default();
    }
    let line_bytes = scroll_line.map_or(0, |line| line.len() + 1);
    !lines.is_empty() && shown_text.len().saturating_sub(line_bytes) < text.len()
}

/// Chooses the rows of a full observation that comes with an annotated picture, and returns which of the numbers in
/// `marked` have one. When the observation is too large, only rows on the picture are kept: an ordinary cut keeps the
/// ends of the page and would leave numbers on the picture that no call can use. What is kept leaves room for the
/// marks and the picture's metadata, so nothing is cut once the numbers are drawn.
pub(super) fn rows_for_marks(
    obs: &mut Value,
    built: &mut BuiltObservation,
    marked: &HashSet<usize>,
    max_bytes: usize,
) -> HashSet<usize> {
    const PICTURE_META_BYTES: usize = 2048;
    const MARK_BYTES: usize = 96;
    let room = max_bytes.saturating_sub(PICTURE_META_BYTES);
    if json_byte_len(obs) + marked.len() * MARK_BYTES <= room && !exceeds_snapshot_char_cap(obs) {
        return marked.clone();
    }
    let scroll_line = built.snapshot.scroll_line.clone().unwrap_or_default();
    let elements = obs["elements"].as_array().map_or(&[][..], Vec::as_slice);
    let mut bytes = json_byte_len(obs) + json_str_bytes(&scroll_line) + OMITTED_META_HEADROOM_BYTES
        - json_byte_len(&obs["elements"])
        - json_str_bytes(obs["indexedText"].as_str().unwrap_or_default());
    let mut chars = scroll_line.chars().count();
    let mut kept = Vec::new();
    let mut rows = Vec::new();
    let mut numbers = HashSet::new();
    for (entry, row) in elements.iter().zip(&built.rows) {
        let Some(number) = shown_number(entry).filter(|n| marked.contains(n)) else {
            continue;
        };
        let line = &built.text[row.clone()];
        let row_bytes = json_byte_len(entry) + json_str_bytes(line) + 1 + MARK_BYTES;
        let row_chars = line.chars().count() + 1;
        if bytes + row_bytes > room || chars + row_chars > COMPRESSED_SNAPSHOT_MAX_CHARS {
            continue;
        }
        bytes += row_bytes;
        chars += row_chars;
        kept.push(entry.clone());
        rows.push(row.clone());
        numbers.insert(number);
    }
    // No row on the picture fits: the observation stays as it is, to be cut like any other.
    if numbers.is_empty() {
        return numbers;
    }
    let left_out = elements.len() - kept.len();
    let lines: Vec<&str> = rows.iter().map(|row| &built.text[row.clone()]).collect();
    obs["indexedText"] = json!(under_scroll_line(
        built.snapshot.scroll_line.as_deref(),
        &lines.join("\n")
    ));
    obs["elements"] = Value::Array(kept);
    built.rows = rows;
    if left_out > 0 {
        obs["truncated"] = json!(true);
        obs["complete"] = json!(false);
        try_record_dropped_elements(obs, left_out, usize::MAX);
    }
    numbers
}

fn shown_number(entry: &Value) -> Option<usize> {
    entry["index"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
}

/// The numbers of the elements an observation shows with their rows.
fn shown_numbers(obs: &Value) -> HashSet<usize> {
    let has_rows = obs["indexedText"]
        .as_str()
        .is_some_and(|text| !text.is_empty());
    obs["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|_| has_rows)
        .filter_map(shown_number)
        .collect()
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
    scroll_line: Option<&str>,
    lines: &[&str],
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

    if lines.is_empty() {
        try_record_dropped_elements(obs, dropped_tail, max_bytes);
        return true;
    }
    let joined_all = under_scroll_line(scroll_line, &lines.join("\n"));
    obs["elements"] = Value::Array(elements.clone());
    obs["indexedText"] = Value::String(joined_all);
    if json_byte_len(obs) <= max_bytes && !exceeds_snapshot_char_cap(obs) {
        try_record_dropped_elements(obs, dropped_tail, max_bytes);
        return true;
    }

    // The most rows whose head and tail fit both caps, with a line where the middle was.
    let row_cap = max_bytes.saturating_sub(OMITTED_META_HEADROOM_BYTES);
    let mut fits = |kept: usize| {
        put_rows(obs, &elements, scroll_line, lines, kept, None);
        json_byte_len(obs) <= row_cap && !exceeds_snapshot_char_cap(obs)
    };
    let (mut low, mut high) = (0usize, count.saturating_sub(1));
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        if fits(mid) {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    // A row too long to fit whole (an article, a log) still shows how it begins.
    put_rows(obs, &elements, scroll_line, lines, low, None);
    let mut kept = low;
    let next = &lines[head_rows(low)];
    let room = COMPRESSED_SNAPSHOT_MAX_CHARS
        .saturating_sub(obs["indexedText"].as_str().map_or(0, |t| t.chars().count()) + 1);
    let mut piece_bytes = row_cap.saturating_sub(json_byte_len(obs));
    let least = OBSERVATION_TRUNCATION_MARKER.len() + 16;
    while piece_bytes > least && room > least {
        let piece = truncate_str_to_json_bytes_and_chars(
            next,
            piece_bytes,
            room,
            OBSERVATION_TRUNCATION_MARKER,
        )
        .unwrap_or_else(|| (*next).to_owned());
        put_rows(obs, &elements, scroll_line, lines, low, Some(&piece));
        if json_byte_len(obs) <= row_cap && !exceeds_snapshot_char_cap(obs) {
            kept = low + 1;
            break;
        }
        piece_bytes = piece_bytes * 3 / 4;
    }
    if kept == low {
        put_rows(obs, &elements, scroll_line, lines, low, None);
    }
    if json_byte_len(obs) > max_bytes {
        obs["indexedText"] = json!("");
        if json_byte_len(obs) > max_bytes {
            return false;
        }
    }
    try_record_dropped_elements(obs, dropped_tail + (count - kept), max_bytes);
    true
}

/// Of `kept` rows, how many come from the top; the rest come from the end.
fn head_rows(kept: usize) -> usize {
    kept - kept / 4
}

/// Shows the scroll line, the first and last of `kept` rows, and `piece` of the row after the first ones.
fn put_rows(
    obs: &mut Value,
    elements: &[Value],
    scroll_line: Option<&str>,
    lines: &[&str],
    kept: usize,
    piece: Option<&str>,
) {
    let head = head_rows(kept);
    let tail = lines.len() - (kept - head);
    let first_out = head + usize::from(piece.is_some());
    let mut rows: Vec<&str> = lines[..head].to_vec();
    rows.extend(piece);
    let gap = match tail - first_out {
        0 => None,
        left => Some(format!(
            "{OBSERVATION_TRUNCATION_MARKER} {left} rows left out here"
        )),
    };
    rows.extend(gap.as_deref());
    rows.extend_from_slice(&lines[tail..]);
    obs["indexedText"] = json!(under_scroll_line(scroll_line, &rows.join("\n")));
    let shown = [&elements[..first_out], &elements[tail..]].concat();
    obs["elements"] = Value::Array(shown);
}

/// Keeps a shortened read's whole text for the cell's end, newest last, within a few MiB.
pub(super) fn keep_long_read(reads: &mut Vec<(String, String)>, id: &str, text: String) {
    const MAX_READS: usize = 8;
    const MAX_BYTES: usize = 1024 * 1024;
    if text.len() > MAX_BYTES {
        return;
    }
    if reads.len() == MAX_READS {
        reads.remove(0);
    }
    reads.push((id.to_owned(), text));
}
