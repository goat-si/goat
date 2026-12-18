//! Safe FTS5 query escaping: converts arbitrary UTF-8 user input into a bounded, syntax-safe
//! FTS5 `MATCH` expression that never triggers SQLite FTS5 parser errors or panics.

use std::collections::HashSet;

use crate::fts::{MAX_FTS_QUERY_BYTES, MAX_FTS_QUERY_TOKENS};

/// Truncates `input` to at most `max_bytes` on a valid UTF-8 char boundary.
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

/// Returns `true` for Unicode combining diacritical marks that SQLite's `unicode61 remove_diacritics 2`
/// folds into the preceding character rather than treating as token separators.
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

/// Converts arbitrary user text into a safe FTS5 prefix-AND query (`"tok1"* AND "tok2"*`).
///
/// - Strips NUL/control characters and splits on non-alphanumeric delimiters matching SQLite's
///   `unicode61` tokenizer (preserving combining marks inside a token so decomposed Unicode such
///   as `cafe\u{0301}ine` matches composed `caféine`).
/// - Deduplicates tokens case-insensitively and caps at `MAX_FTS_QUERY_TOKENS`.
/// - Returns `None` when the input contains no searchable tokens (empty / punctuation-only).
pub fn build_safe_fts_query(raw: &str) -> Option<String> {
    let bounded = floor_char_boundary(raw, MAX_FTS_QUERY_BYTES);
    let mut tokens: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut current = String::new();

    for ch in bounded.chars() {
        if ch.is_alphanumeric() {
            current.push(ch);
        } else if is_combining_diacritic(ch) {
            // Skip combining marks without breaking the active token so decomposed input matches
            // SQLite `unicode61 remove_diacritics 2` indexed tokens.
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
