//! Persistent sensitive form value redaction across `type="password"` -> `"text"` toggles,
//! whitespace/zero-width normalization, and cross-frame split-fragment matching.

use super::dynamic_secrets::word_boundaries;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Snapshot redaction placeholder for persistently tracked sensitive form values.
pub const SNAPSHOT_REDACTED: &str = "[redacted]";

/// Isolated-world script that weakly tracks `type="password"` and sensitive `autocomplete`
/// elements per document using native prototype getters and per-element exception isolation.
pub(crate) const SENSITIVE_TRACKER_SCRIPT: &str =
    include_str!("../../../../packages/browser-core/src/page-scripts/sensitive_tracker.js");

fn is_zero_width_or_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// Normalizes `raw` by stripping zero-width/format characters and collapsing Unicode whitespace
/// runs into single ASCII spaces, returning `(normalized, char_orig_byte_spans)`.
fn normalize_with_spans(raw: &str) -> (String, Vec<(usize, usize)>) {
    let mut norm = String::with_capacity(raw.len());
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(raw.len());
    let mut in_ws = false;

    for (byte_idx, ch) in raw.char_indices() {
        let next_idx = byte_idx + ch.len_utf8();
        if is_zero_width_or_format(ch) {
            if let Some(last) = spans.last_mut()
                && in_ws
            {
                last.1 = next_idx;
            }
            continue;
        }
        if ch.is_whitespace() {
            if in_ws {
                if let Some(last) = spans.last_mut() {
                    last.1 = next_idx;
                }
            } else {
                norm.push(' ');
                spans.push((byte_idx, next_idx));
                in_ws = true;
            }
            continue;
        }
        in_ws = false;
        norm.push(ch);
        spans.push((byte_idx, next_idx));
    }
    (norm, spans)
}

/// Strips zero-width/format obfuscation characters and collapses Unicode whitespace runs.
pub(crate) fn normalize_for_secret_match(raw: &str) -> String {
    normalize_with_spans(raw).0
}

fn prepare_normalized_needles(secrets: &[String]) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for raw in secrets {
        let norm = normalize_for_secret_match(raw).trim().to_owned();
        if !norm.is_empty() && !unique.contains(&norm) {
            unique.push(norm);
        }
    }
    unique.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    unique
}

fn needs_word_boundary(needle: &str) -> bool {
    let char_len = needle.chars().count();
    char_len < 4 || ((3..=6).contains(&needle.len()) && needle.bytes().all(|b| b.is_ascii_digit()))
}

/// Returns true if `text` contains any secret after zero-width and whitespace normalization.
pub(crate) fn contains_normalized_secret(text: &str, secrets: &[String]) -> bool {
    let needles = prepare_normalized_needles(secrets);
    if needles.is_empty() {
        return false;
    }
    let norm = normalize_for_secret_match(text);
    needles.iter().any(|needle| {
        let word_bounded = needs_word_boundary(needle);
        norm.match_indices(needle)
            .any(|(start, _)| !word_bounded || word_boundaries(&norm, start, start + needle.len()))
    })
}

/// Redacts all secrets found after zero-width/whitespace normalization, mapping normalized match
/// positions back to the exact original byte ranges in `text`.
pub(crate) fn redact_normalized_secrets(
    text: &str,
    secrets: &[String],
    replacement: &str,
) -> String {
    let entries: Vec<(String, bool)> = secrets.iter().map(|s| (s.clone(), false)).collect();
    redact_normalized_secrets_with_flags(text, &entries, replacement)
}

/// Redacts secrets after zero-width/whitespace normalization while respecting per-secret
/// `word_bounded` requirements (for example 3-5 char secret-named cookies).
pub(crate) fn redact_normalized_secrets_with_flags(
    text: &str,
    secrets: &[(String, bool)],
    replacement: &str,
) -> String {
    if secrets.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    let mut unique: HashMap<String, bool> = HashMap::new();
    for (raw, caller_wb) in secrets {
        let norm = normalize_for_secret_match(raw).trim().to_owned();
        if norm.is_empty() {
            continue;
        }
        let wb = *caller_wb || needs_word_boundary(&norm);
        // If any source requires an unbounded match for the same string, preserve unboundedness.
        unique
            .entry(norm)
            .and_modify(|old| *old &= wb)
            .or_insert(wb);
    }
    if unique.is_empty() {
        return text.to_owned();
    }
    let mut needles: Vec<(String, bool)> = unique.into_iter().collect();
    needles.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));

    let (norm, spans) = normalize_with_spans(text);
    if norm.is_empty() || spans.is_empty() {
        return text.to_owned();
    }

    // Build byte-offset -> char-index lookup in `norm`.
    let mut byte_to_char: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (ci, (bi, _)) in norm.char_indices().enumerate() {
        byte_to_char.push((bi, ci));
    }
    let char_index_at = |byte_pos: usize| -> Option<usize> {
        byte_to_char
            .binary_search_by_key(&byte_pos, |(bi, _)| *bi)
            .ok()
            .map(|idx| byte_to_char[idx].1)
    };

    let mut orig_ranges: Vec<(usize, usize)> = Vec::new();
    for (needle, word_bounded) in &needles {
        for (start_byte, _) in norm.match_indices(needle) {
            let end_byte = start_byte + needle.len();
            if *word_bounded && !word_boundaries(&norm, start_byte, end_byte) {
                continue;
            }
            let Some(start_ci) = char_index_at(start_byte) else {
                continue;
            };
            let matched_chars = needle.chars().count();
            let Some(end_ci) = start_ci.checked_add(matched_chars) else {
                continue;
            };
            if end_ci == 0 || end_ci > spans.len() {
                continue;
            }
            orig_ranges.push((spans[start_ci].0, spans[end_ci - 1].1));
        }
    }

    if orig_ranges.is_empty() {
        return text.to_owned();
    }

    // Merge overlapping original byte ranges.
    orig_ranges.sort_unstable_by_key(|&(start, end)| (start, end));
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(orig_ranges.len());
    for (start, end) in orig_ranges {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (start, end) in merged {
        if start >= cursor
            && end <= text.len()
            && text.is_char_boundary(start)
            && text.is_char_boundary(end)
        {
            out.push_str(&text[cursor..start]);
            out.push_str(replacement);
            cursor = end;
        }
    }
    if cursor <= text.len() && text.is_char_boundary(cursor) {
        out.push_str(&text[cursor..]);
    }
    out
}

/// Detects secrets split across multiple frames/elements (both directly concatenated and joined by
/// spaces, after zero-width/whitespace normalization) and replaces contributing text/name/value
/// fragments with `replacement`.
pub(crate) fn redact_cross_frame_fragments(
    elements: &mut [Value],
    secrets: &[String],
    replacement: &str,
) -> bool {
    let needles = prepare_normalized_needles(secrets);
    if needles.is_empty() || elements.is_empty() {
        return false;
    }

    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum FieldSlot {
        Text,
        Name,
        FieldValue,
        Selected(usize),
        Option(usize),
    }

    // Collect normalized non-empty textual fragments across all frames/elements.
    let mut segments: Vec<(usize, FieldSlot, String)> = Vec::new();
    for (idx, el) in elements.iter().enumerate() {
        if let Some(s) = el.get("text").and_then(Value::as_str) {
            let norm = normalize_for_secret_match(s).trim().to_owned();
            if !norm.is_empty() {
                segments.push((idx, FieldSlot::Text, norm));
            }
        }
        if let Some(s) = el.get("name").and_then(Value::as_str) {
            let norm = normalize_for_secret_match(s).trim().to_owned();
            if !norm.is_empty() {
                segments.push((idx, FieldSlot::Name, norm));
            }
        }
        if let Some(s) = el.pointer("/field/value").and_then(Value::as_str) {
            let norm = normalize_for_secret_match(s).trim().to_owned();
            if !norm.is_empty() {
                segments.push((idx, FieldSlot::FieldValue, norm));
            }
        }
        for (key, slot) in [
            ("selected", FieldSlot::Selected as fn(usize) -> FieldSlot),
            ("options", FieldSlot::Option),
        ] {
            let labels = el["field"][key].as_array();
            for (at, label) in labels.into_iter().flatten().enumerate() {
                let label = label.as_str().or(label["label"].as_str()).unwrap_or("");
                let norm = normalize_for_secret_match(label).trim().to_owned();
                if !norm.is_empty() {
                    segments.push((idx, slot(at), norm));
                }
            }
        }
    }
    if segments.is_empty() {
        return false;
    }

    let mut flagged: HashSet<(usize, FieldSlot)> = HashSet::new();
    let is_label = |slot: &FieldSlot| matches!(slot, FieldSlot::Selected(_) | FieldSlot::Option(_));
    let ids = elements.iter().enumerate();
    let ids = ids.filter_map(|(at, el)| Some((el["backendNodeId"].as_u64()?, at)));
    let places: HashMap<u64, usize> = ids.collect();
    let up = |at: &usize| {
        places
            .get(&elements[*at]["parentBackendNodeId"].as_u64()?)
            .copied()
    };
    let around = |at: &usize| std::iter::successors(up(at), up).take(128);
    let is_words = |at: usize| elements[at]["nameFrom"] == "words";
    // The elements whose words other rows in them give too.
    let mut repeats: HashSet<usize> = HashSet::new();
    for (at, slot, _) in &segments {
        if *slot == FieldSlot::Text || *slot == FieldSlot::Name && is_words(*at) {
            repeats.extend(around(at));
        }
        if *slot == FieldSlot::Text {
            repeats.insert(*at);
        }
    }
    // The labels of a list stand between the texts around it, which can hold the two halves of a secret. So does a name
    // that the page does not draw, and one that repeats the texts in it.
    let once = |at: usize, slot: &FieldSlot| {
        let from = &elements[at]["nameFrom"];
        *slot != FieldSlot::Name || from != "extra" && !(from == "words" && repeats.contains(&at))
    };
    let kinds: [&dyn Fn(usize, &FieldSlot) -> bool; 4] = [
        &|_, _| true,
        &|_, slot| !is_label(slot),
        &once,
        &|at, slot| !is_label(slot) && once(at, slot),
    ];
    for (sep, is_read) in kinds.iter().flat_map(|kind| [("", kind), (" ", kind)]) {
        let segments = segments.iter().filter(|(at, slot, _)| is_read(*at, slot));
        let mut joined = String::new();
        let mut ranges: Vec<(usize, usize, usize, FieldSlot)> = Vec::new();
        for (seg_i, (elem_idx, slot, text)) in segments.enumerate() {
            if seg_i > 0 && !sep.is_empty() {
                joined.push_str(sep);
            }
            let start = joined.len();
            joined.push_str(text);
            let end = joined.len();
            ranges.push((start, end, *elem_idx, *slot));
        }

        for needle in &needles {
            // Only multi-char needles (>= 4 chars) trigger cross-element split matching to avoid
            // false positives on short 1-3 char values spanning unrelated words.
            if needle.chars().count() < 4 {
                continue;
            }
            for (m_start, _) in joined.match_indices(needle) {
                let m_end = m_start + needle.len();
                let first = ranges.partition_point(|range| range.1 <= m_start);
                let hit = ranges[first..].iter().take_while(|range| range.0 < m_end);
                flagged.extend(hit.map(|range| (range.2, range.3)));
            }
        }
    }
    // Each label of a list can be the one next to what stands before or after the list.
    let runs: Vec<_> = segments.chunk_by(|a, b| a.0 == b.0).collect();
    let lists = |run: &[(usize, FieldSlot, String)]| run.iter().any(|part| is_label(&part.1));
    for pair in runs
        .windows(2)
        .filter(|pair| lists(pair[0]) || lists(pair[1]))
    {
        for needle in needles.iter().filter(|needle| needle.chars().count() >= 4) {
            for (at, _) in needle.char_indices().skip(1) {
                let (start, end) = (needle[..at].trim_end(), needle[at..].trim_start());
                let before: Vec<_> = pair[0].iter().filter(|p| p.2.ends_with(start)).collect();
                if before.is_empty() || start.is_empty() || end.is_empty() {
                    continue;
                }
                let after: Vec<_> = pair[1].iter().filter(|p| p.2.starts_with(end)).collect();
                if !after.is_empty() {
                    // The text beside a list is as it was without one.
                    let both = before.into_iter().chain(after);
                    let labels = both.filter(|part| is_label(&part.1));
                    flagged.extend(labels.map(|part| (part.0, part.1)));
                }
            }
        }
    }
    // A chosen label is listed too.
    for run in runs.iter().filter(|run| lists(run)) {
        let labels = || run.iter().filter(|part| is_label(&part.1));
        let hidden = labels().filter(|part| flagged.contains(&(part.0, part.1)));
        let hidden: HashSet<&str> = hidden.map(|part| part.2.as_str()).collect();
        flagged.extend(
            labels()
                .filter(|p| hidden.contains(p.2.as_str()))
                .map(|p| (p.0, p.1)),
        );
    }

    if flagged.is_empty() {
        return false;
    }
    // A name can repeat what was found, on the element itself, around it and inside it.
    let mut found: HashMap<usize, Vec<&str>> = HashMap::new();
    for (at, slot, text) in &segments {
        if matches!(slot, FieldSlot::Text | FieldSlot::Name) && flagged.contains(&(*at, *slot)) {
            found.entry(*at).or_default().push(text);
        }
    }
    let names = segments
        .iter()
        .filter(|(_, slot, _)| *slot == FieldSlot::Name);
    let names: HashMap<usize, &str> = names.map(|(at, _, name)| (*at, name.as_str())).collect();
    let mut repeating = Vec::new();
    for (at, texts) in &found {
        for near in around(at).chain([*at]) {
            if names
                .get(&near)
                .is_some_and(|name| texts.iter().any(|text| name.contains(text)))
            {
                repeating.push((near, FieldSlot::Name));
            }
        }
    }
    for (at, name) in &names {
        let mut outer = around(at).filter_map(|up| found.get(&up)).flatten();
        if outer.any(|text| name.contains(text)) {
            repeating.push((*at, FieldSlot::Name));
        }
    }
    flagged.extend(repeating);

    for (elem_idx, slot) in flagged {
        if let Some(el) = elements.get_mut(elem_idx) {
            match slot {
                FieldSlot::Text => el["text"] = Value::String(replacement.to_owned()),
                FieldSlot::Name => el["name"] = Value::String(replacement.to_owned()),
                FieldSlot::FieldValue => {
                    if let Some(field) = el.get_mut("field").and_then(Value::as_object_mut) {
                        field.insert("value".to_owned(), Value::String(replacement.to_owned()));
                    }
                }
                FieldSlot::Selected(at) => el["field"]["selected"][at] = replacement.into(),
                // Which labels of a list are hidden would tell what the secret is.
                FieldSlot::Option(_) => {
                    let field = el.get_mut("field").and_then(Value::as_object_mut);
                    if let Some(field) = field
                        && let Some(Value::Array(options)) = field.remove("options")
                    {
                        let more = field.get("moreOptions").and_then(Value::as_u64);
                        let more = more.unwrap_or(0) + options.len() as u64;
                        field.insert("moreOptions".into(), more.into());
                    }
                }
            }
        }
    }
    true
}

/// Redacts a form element's value for browser snapshots: any element ever tracked as
/// `type="password"` or sensitive `autocomplete` (even after JS toggles `type` to `"text"`/`"tel"`)
/// is unconditionally replaced with `[redacted]`.
pub fn redact_snapshot_form_value(
    value: &str,
    was_ever_sensitive: bool,
    secrets: &[String],
) -> String {
    if was_ever_sensitive {
        return SNAPSHOT_REDACTED.to_owned();
    }
    if super::redact::contains_luhn_card_number(value) {
        return SNAPSHOT_REDACTED.to_owned();
    }
    redact_normalized_secrets(value, secrets, SNAPSHOT_REDACTED)
}
