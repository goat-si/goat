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

/// Converts arbitrary user text into a safe FTS5 prefix-AND query (`"tok1"* AND "tok2"*`).
///
/// - Strips NUL/control characters and splits on non-alphanumeric delimiters matching SQLite's
///   `unicode61` tokenizer so operators (`AND`, `OR`, `NOT`, `NEAR`, `:`, `^`, `*`, `"`, `(`, `)`)
///   are treated strictly as literal terms or separators.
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
