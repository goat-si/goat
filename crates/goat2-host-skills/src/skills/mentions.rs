//! Parse skill mentions in authored turn text.

use std::collections::HashSet;

/// Return unique names in first-use order. Ignore slash commands and numeric amounts.
/// Split on whitespace. Require a leading currency sign and at least one ASCII letter.
pub fn mentioned_skill_names(text: &str) -> Vec<String> {
    if text.trim_start().starts_with('/') {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for token in text.split_whitespace() {
        let mut chars = token.chars();
        let Some(first) = chars.next() else {
            continue;
        };
        if !is_currency_sigil(first) {
            continue;
        }
        let rest = chars.as_str();
        // Preserve internal colons in qualified names.
        let trimmed = rest.trim_end_matches(['.', ',', ';', '!', '?', ')', ']']);
        if trimmed.is_empty() || is_numeric_amount(trimmed) {
            continue;
        }
        if !trimmed.chars().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        let valid_chars = trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-' | '.'));
        let starts_alnum = trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        if valid_chars && starts_alnum && seen.insert(trimmed.to_owned()) {
            names.push(trimmed.to_owned());
        }
    }
    names
}

fn is_currency_sigil(c: char) -> bool {
    matches!(
        c,
        '$' | '€'
            | '£'
            | '¥'
            | '₩'
            | '₹'
            | '₽'
            | '₺'
            | '₫'
            | '₱'
            | '฿'
            | '₪'
            | '₴'
            | '₦'
            | '₲'
            | '₵'
            | '₡'
            | '₭'
            | '₮'
            | '₼'
            | '₾'
            | '₿'
    )
}

fn is_numeric_amount(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_digit() {
        return false;
    }
    let mut i = 0;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || matches!(bytes[i], b'_' | b'.')) {
        i += 1;
    }
    if i == bytes.len() {
        return true;
    }
    let suffix = &bytes[i..];
    if suffix.len() == 1
        && matches!(
            suffix[0],
            b'k' | b'K' | b'm' | b'M' | b'b' | b'B' | b't' | b'T'
        )
    {
        return true;
    }
    if suffix.len() >= 2
        && matches!(suffix[0], b'e' | b'E')
        && suffix[1..].iter().all(u8::is_ascii_digit)
    {
        return true;
    }
    false
}
