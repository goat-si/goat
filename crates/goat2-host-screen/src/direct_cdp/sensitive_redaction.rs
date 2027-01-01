//! Persistent sensitive form value redaction across `type="password"` -> `"text"` toggles,
//! whitespace/zero-width normalization, and cross-frame split-fragment matching.

use super::dynamic_secrets::word_boundaries;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};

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

/// Whether a text is too common to count as a part of a secret wherever it stands: a letter, or a number as in a calendar.
fn is_short(text: &str) -> bool {
    text.chars().count() < 2 || text.bytes().all(|b| b.is_ascii_digit())
}

/// Whether a secret can be put together from these texts in any order.
fn can_build(secret: &str, texts: &HashSet<&str>) -> bool {
    let mut reached = BTreeSet::from([0]);
    while let Some(at) = reached.pop_first() {
        let rest = secret[at..].trim_start();
        if rest.is_empty() {
            return true;
        }
        let ends = rest.char_indices().map(|(end, c)| end + c.len_utf8());
        let ends = ends.filter(|end| texts.contains(rest[..*end].trim_end()));
        reached.extend(ends.map(|end| secret.len() - rest.len() + end));
    }
    false
}

/// How much of a secret each text can begin with at its end: all of it when it holds the whole. None when that takes too
/// long to tell.
fn beginnings(texts: &[&str], secret: &str, left: &mut usize) -> Option<Vec<Vec<usize>>> {
    let begin = |text: &&str| {
        let most = secret.len().min(text.len() + 2);
        *left = left.checked_sub(most)?;
        let last = text.as_bytes().last();
        let ends = (1..most).filter(|at| secret.is_char_boundary(*at));
        let ends = ends.filter(|at| {
            let part = secret[..*at].trim_end();
            part.as_bytes().last() == last && text.ends_with(part)
        });
        Some(
            ends.chain(text.contains(secret).then_some(secret.len()))
                .collect(),
        )
    };
    texts.iter().map(begin).collect()
}

/// Which of the texts hold the parts of a secret that is split over them, or None when that takes too long to tell. The
/// texts with its parts stand next to each other. With gaps others may stand between, and then no part [is_short].
fn split_over(
    texts: &[(&str, &[usize])],
    secret: &str,
    gaps: bool,
    left: &mut usize,
) -> Option<Vec<usize>> {
    let size = secret.len();
    // How much of the secret is there after a text, when the texts before it gave the first `from` bytes.
    let mut after = |(text, begins): &(&str, &[usize]), from: usize| -> Option<Vec<usize>> {
        let mut all = Vec::new();
        if from == 0 {
            *left = left.checked_sub(1 + begins.len())?;
            all.extend(*begins);
        } else {
            *left = left.checked_sub(16)?;
            let rest = secret[from..].trim_start();
            if rest.starts_with(text) {
                all.push(size - rest.len() + text.len());
            } else if text.starts_with(rest) {
                all.push(size);
            }
        }
        all.retain(|to| !gaps || !is_short(secret[from..*to].trim()));
        Some(all)
    };
    let mut given = vec![BTreeSet::from([0])];
    for text in texts {
        let before = &given[given.len() - 1];
        let mut now = BTreeSet::from([0]);
        for from in before {
            now.extend(after(text, *from)?.into_iter().filter(|at| *at < size));
        }
        if gaps {
            now.extend(before);
        }
        given.push(now);
    }
    let mut parts = Vec::new();
    let mut wanted = BTreeSet::from([size]);
    for (n, text) in texts.iter().enumerate().rev() {
        let mut before = BTreeSet::from([size]);
        for from in &given[n] {
            if after(text, *from)?.iter().any(|at| wanted.contains(at)) {
                before.insert(*from);
                parts.push(n);
            }
        }
        if gaps {
            before.extend(&wanted);
        }
        before.remove(&0);
        wanted = before;
    }
    Some(parts)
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
        /// A text the page draws and only a name says: before the row or after it.
        Unsaid(&'static str, usize),
        FieldValue,
        Selected(usize),
        Option(usize),
    }

    // Collect normalized non-empty textual fragments across all frames/elements.
    let mut segments: Vec<(usize, FieldSlot, String)> = Vec::new();
    for (idx, el) in elements.iter().enumerate() {
        let unsaid = |key: &'static str| {
            let texts = el[key].as_array().into_iter().flatten().enumerate();
            texts.filter_map(move |(at, text)| {
                let norm = normalize_for_secret_match(text[0].as_str()?);
                let norm = norm.trim().to_owned();
                (!norm.is_empty()).then_some((idx, FieldSlot::Unsaid(key, at), norm))
            })
        };
        segments.extend(unsaid("unsaid"));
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
        segments.extend(unsaid("after"));
    }
    if segments.is_empty() {
        return false;
    }

    // Halves of a secret can stand around a name, a label or a text that only a name says, or be one, so the texts are
    // searched with and without each of these. A name that repeats the words in it is not searched: they are.
    let is_label = |slot: &FieldSlot| matches!(slot, FieldSlot::Selected(_) | FieldSlot::Option(_));
    let unsaid = |at: usize, key: &str, n: usize| &elements[at][key][n];
    // There are three ways for names and for unsaid texts: none, those of a read too, and all.
    let stream = |names: u8, unsaid_too: u8, labels: bool| -> Vec<usize> {
        let with = |n: &usize| match segments[*n] {
            (_, FieldSlot::Text | FieldSlot::FieldValue, _) => true,
            (at, FieldSlot::Name, _) => {
                let is_known = elements[at]["words"] != true && elements[at]["aside"] != true;
                let is_new = elements[at]["words"] != true;
                elements[at]["own"] == true || names > 0 && is_known || names > 1 && is_new
            }
            (at, FieldSlot::Unsaid(key, n), _) => {
                unsaid_too > 1 || unsaid_too > 0 && unsaid(at, key, n)[2] != true
            }
            _ => labels,
        };
        (0..segments.len()).filter(with).collect()
    };
    let ways = (0..18).map(|way| stream(way / 6, way / 2 % 3, way % 2 > 0));
    let streams: HashSet<Vec<usize>> = ways.collect();
    let mut left = 400_000_000;
    let mut flagged: HashSet<(usize, FieldSlot)> = HashSet::new();
    let words: Vec<&str> = segments.iter().map(|part| part.2.as_str()).collect();
    let far = stream(2, 2, true);
    // Only secrets of 4 characters or more are searched for in parts: fewer span unrelated words.
    for needle in needles.iter().filter(|needle| needle.chars().count() >= 4) {
        let begins = beginnings(&words, needle, &mut left);
        let searches = streams.iter().map(|stream| (stream, false));
        for (stream, gaps) in searches.chain([(&far, true)]) {
            let parts = begins.as_ref().and_then(|begins| {
                let texts = stream.iter().map(|n| (words[*n], begins[*n].as_slice()));
                split_over(&texts.collect::<Vec<_>>(), needle, gaps, &mut left)
            });
            // What could not be searched is hidden.
            let parts = parts.unwrap_or_else(|| (0..stream.len()).collect());
            let parts = parts.into_iter().map(|n| &segments[stream[n]]);
            // Texts far apart are only hidden where a name is all that says them.
            let parts = parts
                .filter(|part| !gaps || matches!(part.1, FieldSlot::Name | FieldSlot::Unsaid(..)));
            flagged.extend(parts.map(|part| (part.0, part.1)));
        }
    }
    // Short texts can be parts of a secret in any order. All that only a name says are hidden then: which of them the secret
    // has would tell what it is.
    let whole: HashSet<&str> = segments.iter().map(|part| part.2.as_str()).collect();
    let mut codes = needles
        .iter()
        .filter(|needle| (4..=64).contains(&needle.len()));
    if codes.any(|code| can_build(code, &whole)) {
        let only_named = segments.iter().filter(|(at, slot, text)| {
            is_short(text)
                && match slot {
                    FieldSlot::Name => {
                        elements[*at]["aside"] == true && elements[*at]["own"] != true
                    }
                    FieldSlot::Unsaid(key, n) => unsaid(*at, key, *n)[2] == true,
                    _ => false,
                }
        });
        flagged.extend(only_named.map(|part| (part.0, part.1)));
    }
    // Each label of a list can be the one next to what stands before or after the list.
    let lists = |run: &[(usize, FieldSlot, String)]| run.iter().any(|part| is_label(&part.1));
    let views = [stream(1, 1, true), stream(2, 2, true)];
    let views = views.map(|view| {
        view.iter()
            .map(|n| segments[*n].clone())
            .collect::<Vec<_>>()
    });
    let views = views
        .each_ref()
        .map(|view| view.chunk_by(|a, b| a.0 == b.0).collect::<Vec<_>>());
    let pairs = views.iter().flat_map(|runs| runs.windows(2));
    for pair in pairs.filter(|pair| lists(pair[0]) || lists(pair[1])) {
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
    let runs = segments.chunk_by(|a, b| a.0 == b.0);
    for run in runs.filter(|run| lists(run)) {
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
    // A name can repeat what was found, around it, inside it and, as a longer text, anywhere.
    let ids = elements.iter().enumerate();
    let ids = ids.filter_map(|(at, el)| Some((el["backendNodeId"].as_u64()?, at)));
    let places: HashMap<u64, usize> = ids.collect();
    let place = |id: &Value| places.get(&id.as_u64()?).copied();
    let up = |at: &usize| place(&elements[*at]["parentBackendNodeId"]);
    let around = |at: usize| std::iter::successors(Some(at), up).take(128);
    let mut found: HashMap<usize, Vec<&str>> = HashMap::new();
    let mut anywhere: HashSet<&str> = HashSet::new();
    for (at, slot, text) in segments.iter().filter(|p| flagged.contains(&(p.0, p.1))) {
        let home = match slot {
            FieldSlot::Text | FieldSlot::Name => Some(*at),
            FieldSlot::Unsaid(key, n) => place(&unsaid(*at, key, *n)[1]),
            _ => continue,
        };
        if let Some(home) = home {
            found.entry(home).or_default().push(text);
        }
        let least = if matches!(slot, FieldSlot::Unsaid(..)) {
            2
        } else {
            4
        };
        anywhere.extend(Some(text.as_str()).filter(|text| text.chars().count() >= least));
    }
    let mut inside: HashMap<usize, Vec<&str>> = HashMap::new();
    for (at, texts) in &found {
        for near in around(*at) {
            inside.entry(near).or_default().extend(texts);
        }
    }
    let mut repeating = Vec::new();
    for (at, slot, name) in &segments {
        let outer = around(*at).filter_map(|up| found.get(&up));
        let mut near = outer.chain(inside.get(at)).flatten();
        if *slot == FieldSlot::Name
            && (near.any(|part| name.contains(part))
                || anywhere.iter().any(|part| name.contains(part)))
        {
            repeating.push((*at, FieldSlot::Name));
        }
    }
    flagged.extend(repeating);

    for (elem_idx, slot) in flagged {
        if let Some(el) = elements.get_mut(elem_idx) {
            match slot {
                FieldSlot::Text => el["text"] = Value::String(replacement.to_owned()),
                FieldSlot::Name => el["name"] = Value::String(replacement.to_owned()),
                FieldSlot::Unsaid(..) => {}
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
