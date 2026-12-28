//! `$skill` mention parsing for turn text (split out of `skills/mod.rs`, no behavior change).

use std::collections::HashSet;

/// Extracts unique `$skill` / `$goat:skill` mention names from `text` in order of first
/// appearance (ported from v1 `mentionedSkillNames` + `SKILL_MENTION_PATTERN` in
/// `packages/shared/src/composerInlineTokens.ts` and `builtinSkills/registry.ts`).
///
/// - Leading `/` native slash commands yield an empty list.
/// - Numeric currency values (`$100`, `$5k`, `$1.5k`, `$1e6`, `$42_000`) are ignored.
/// - Token must start at line/string start or after whitespace, begin with `$` (or Unicode
///   currency symbol `\p{Sc}`), contain at least one ASCII letter, and end at whitespace or EOF
///   (optional trailing sentence punctuation like `.` `,` `)` `;` `:` `!` `?` is stripped only
///   when followed by whitespace/EOF so prose like `Use $cxc-loop.` works cleanly).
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
        // Strip trailing prose punctuation (.,;:!?) so "$cxc-loop." or "($goat-discipline)" still
        // matches, without touching colons inside "goat:foo".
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
