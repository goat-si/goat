//! Turn user text into bounded FTS5 prefix searches.

use std::collections::HashSet;

use crate::fts::{MAX_FTS_QUERY_BYTES, MAX_FTS_QUERY_TOKENS};

fn floor_char_boundary(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

fn is_combining_diacritic(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

/// Build a bounded AND of quoted prefixes, deduplicated case-insensitively.
/// Return `None` if the input has no searchable tokens.
pub fn build_safe_fts_query(raw: &str) -> Option<String> {
    let bounded = floor_char_boundary(raw, MAX_FTS_QUERY_BYTES);
    let mut tokens: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut current = String::new();

    for ch in bounded.chars() {
        if ch.is_alphanumeric() {
            current.push(ch);
        } else if is_combining_diacritic(ch) {
            // Ignore combining marks within words to match `unicode61 remove_diacritics 2`.
        } else if !current.is_empty() {
            push_token(&mut current, &mut seen, &mut tokens);
            if tokens.len() >= MAX_FTS_QUERY_TOKENS {
                break;
            }
        }
    }
    if !current.is_empty() && tokens.len() < MAX_FTS_QUERY_TOKENS {
        push_token(&mut current, &mut seen, &mut tokens);
    }

    if tokens.is_empty() {
        return None;
    }
    Some(tokens.join(" AND "))
}

fn push_token(current: &mut String, seen: &mut HashSet<String>, tokens: &mut Vec<String>) {
    let token = std::mem::take(current);
    let key = token.to_lowercase();
    if seen.insert(key) {
        // Defensive quote escaping even though `is_alphanumeric()` already excludes `"`.
        let escaped = token.replace('"', "\"\"");
        tokens.push(format!("\"{escaped}\"*"));
    }
}
