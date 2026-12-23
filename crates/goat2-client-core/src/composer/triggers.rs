// Parity-Pair: packages/goat2-client/src/shared/composerTrigger.ts
//! Composer `@mention`, `/slash`, and `$skill` trigger extraction & clean token replacement.
//!
//! Mirrors `apps/mobile/src/features/threads/composerTriggerParity.ts` with safe UTF-16 caret
//! coordinates for Swift (`NSString`) and Kotlin (`CharSequence`) editors.

use serde::{Deserialize, Serialize};

const MENTION_MULTI_TOKEN_MAX_CHARS: usize = 32;
const MENTION_MULTI_TOKEN_MAX_SPACES: usize = 2;

/// Trigger sigil kind detected at the caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposerTriggerKind {
    Mention,
    SlashCommand,
    Skill,
}

/// Optional explicit `@<prefix>:` narrowing category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MentionPrefix {
    Capability,
    Skill,
    App,
    File,
    Thread,
}

/// Extracted trigger token range and parsed query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerTriggerMatch {
    pub kind: ComposerTriggerKind,
    /// Normalized query after optional `@<prefix>:` or leading `/`.
    pub query: String,
    /// Raw text after the sigil (`@`, `/`, or `$`).
    pub raw_query: String,
    pub prefix: Option<MentionPrefix>,
    pub range_start_utf8: u32,
    pub range_end_utf8: u32,
    pub range_start_utf16: u32,
    pub range_end_utf16: u32,
}

/// Result of replacing a trigger span with a chosen suggestion token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenReplacement {
    pub text: String,
    pub cursor_utf16: u32,
}

/// Detect an active `@mention`, `/slash`, or `$skill` trigger ending at `cursor_utf16`.
///
/// Returns `None` inside Markdown inline code spans or fenced code blocks, on email-like tokens
/// (`a@b.com`), on currency amounts (`$5`, `$10k`), or on multi-segment paths (`/usr/bin`).
pub fn extract_trigger(text: &str, cursor_utf16: u32) -> Option<ComposerTriggerMatch> {
    let cursor_utf8 = utf16_to_utf8_clamped(text, cursor_utf16 as usize);
    if cursor_utf8 == 0 {
        return None;
    }
    if is_cursor_in_markdown_code_context(text, cursor_utf8) {
        return None;
    }

    if let Some(mention) = detect_mention_trigger(text, cursor_utf8) {
        return Some(mention);
    }
    if let Some(skill) = detect_skill_trigger(text, cursor_utf8) {
        return Some(skill);
    }
    detect_slash_trigger(text, cursor_utf8)
}

/// Replace `[range_start_utf16..range_end_utf16]` with `insertion`, optionally appending a single
/// trailing space and swallowing an existing trailing space to avoid mid-sentence double spaces.
pub fn replace_trigger_token(
    text: &str,
    range_start_utf16: u32,
    range_end_utf16: u32,
    insertion: &str,
    append_space: bool,
    swallow_trailing_space: bool,
) -> TokenReplacement {
    let start_utf8 = utf16_to_utf8_clamped(text, range_start_utf16 as usize);
    let end_utf8 = utf16_to_utf8_clamped(text, range_end_utf16 as usize).max(start_utf8);
    let swallow_end = if swallow_trailing_space && text.as_bytes().get(end_utf8) == Some(&b' ') {
        end_utf8 + 1
    } else {
        end_utf8
    };

    let mut out = String::with_capacity(text.len() + insertion.len() + 1);
    out.push_str(&text[..start_utf8]);
    out.push_str(insertion);
    if append_space {
        out.push(' ');
    }
    let new_cursor_utf16 = utf8_to_utf16(&out) as u32;
    out.push_str(&text[swallow_end..]);

    TokenReplacement {
        text: out,
        cursor_utf16: new_cursor_utf16,
    }
}

/// Returns `true` when `cursor_utf8` sits inside a Markdown inline code span or fenced code block.
pub fn is_cursor_in_markdown_code_context(text: &str, cursor_utf8: usize) -> bool {
    let cursor = clamp_to_char_boundary(text, cursor_utf8);
    if cursor == 0 {
        return false;
    }
    let bytes = text.as_bytes();
    let mut fence_char: Option<u8> = None;
    let mut fence_len: usize = 0;
    let mut inline_ticks: usize = 0;
    let mut i = 0;

    while i < cursor {
        let at_line_start = i == 0 || bytes[i - 1] == b'\n';
        if at_line_start {
            let line_end = text[i..].find('\n').map_or(text.len(), |off| i + off);
            // Blank line resets any unclosed inline code span (CommonMark paragraph break).
            if fence_char.is_none() && inline_ticks > 0 && i > 0 {
                let is_blank = bytes[i..line_end]
                    .iter()
                    .all(|b| matches!(b, b' ' | b'\t' | b'\r'));
                if is_blank && line_end < cursor {
                    inline_ticks = 0;
                    i = line_end + 1;
                    continue;
                }
            }

            if inline_ticks == 0 {
                let mut p = i;
                let mut leading_spaces = 0;
                while p < line_end && bytes[p] == b' ' && leading_spaces < 3 {
                    p += 1;
                    leading_spaces += 1;
                }
                if let Some(fc) = fence_char {
                    if bytes.get(p) == Some(&fc) {
                        let mut run = 0;
                        while p + run < line_end && bytes[p + run] == fc {
                            run += 1;
                        }
                        let tail_blank = bytes[p + run..line_end]
                            .iter()
                            .all(|b| matches!(b, b' ' | b'\t' | b'\r'));
                        if run >= fence_len && tail_blank {
                            if line_end >= cursor {
                                return true;
                            }
                            fence_char = None;
                            fence_len = 0;
                            i = line_end + 1;
                            continue;
                        }
                    }
                    if line_end >= cursor {
                        return true;
                    }
                    i = line_end + 1;
                    continue;
                } else if let Some(&marker @ (b'`' | b'~')) = bytes.get(p) {
                    let mut run = 0;
                    while p + run < line_end && bytes[p + run] == marker {
                        run += 1;
                    }
                    if run >= 3 {
                        let info_has_backtick =
                            marker == b'`' && bytes[p + run..line_end].contains(&b'`');
                        if !info_has_backtick {
                            fence_char = Some(marker);
                            fence_len = run;
                            if line_end >= cursor {
                                return true;
                            }
                            i = line_end + 1;
                            continue;
                        }
                    }
                }
            }
        }

        let b = bytes[i];
        if inline_ticks == 0 {
            if b == b'\\' && i + 1 < cursor {
                i += 2;
                continue;
            }
            if b == b'`' {
                let mut run = 0;
                while i + run < cursor && bytes[i + run] == b'`' {
                    run += 1;
                }
                inline_ticks = run;
                i += run;
                continue;
            }
        } else if b == b'`' {
            let mut run = 0;
            while i + run < cursor && bytes[i + run] == b'`' {
                run += 1;
            }
            if run == inline_ticks {
                inline_ticks = 0;
            }
            i += run;
            continue;
        }
        i += 1;
    }

    fence_char.is_some() || inline_ticks > 0
}

fn detect_mention_trigger(text: &str, cursor_utf8: usize) -> Option<ComposerTriggerMatch> {
    let prefix_slice = &text[..cursor_utf8];
    let mut chars_scanned = 0usize;
    let mut spaces_seen = 0usize;
    let mut prev_was_space = false;

    for (idx, ch) in prefix_slice.char_indices().rev() {
        chars_scanned += 1;
        if chars_scanned > MENTION_MULTI_TOKEN_MAX_CHARS + 1 {
            break;
        }
        if matches!(ch, '\n' | '\r' | '\t') {
            break;
        }
        if ch == ' ' {
            if prev_was_space {
                break;
            }
            spaces_seen += 1;
            if spaces_seen > MENTION_MULTI_TOKEN_MAX_SPACES {
                break;
            }
            prev_was_space = true;
            continue;
        }
        prev_was_space = false;
        if ch == '@' && is_trigger_boundary_before(text, idx) {
            let raw_query = &text[idx + 1..cursor_utf8];
            if raw_query.contains("  ") {
                return None;
            }
            let (prefix, query) = parse_mention_prefix(raw_query);
            return Some(build_match(
                text,
                ComposerTriggerKind::Mention,
                query,
                raw_query.to_owned(),
                prefix,
                idx,
                cursor_utf8,
            ));
        }
    }
    None
}

fn detect_skill_trigger(text: &str, cursor_utf8: usize) -> Option<ComposerTriggerMatch> {
    let token_start = find_token_start(text, cursor_utf8);
    let token = &text[token_start..cursor_utf8];
    let raw_query = token.strip_prefix('$')?;
    if !is_trigger_boundary_before(text, token_start) {
        return None;
    }
    if is_currency_amount_query(raw_query) {
        return None;
    }
    if let Some(first) = raw_query.chars().next()
        && !(first.is_alphabetic() || first == '_')
    {
        return None;
    }
    Some(build_match(
        text,
        ComposerTriggerKind::Skill,
        raw_query.to_owned(),
        raw_query.to_owned(),
        None,
        token_start,
        cursor_utf8,
    ))
}

fn detect_slash_trigger(text: &str, cursor_utf8: usize) -> Option<ComposerTriggerMatch> {
    let token_start = find_token_start(text, cursor_utf8);
    let token = &text[token_start..cursor_utf8];
    let raw_query = token.strip_prefix('/')?;
    if !is_slash_boundary_before(text, token_start) {
        return None;
    }
    // Reject file paths like `/usr/bin` or `//comment` once a second slash appears.
    if raw_query.contains('/') {
        return None;
    }
    if raw_query
        .chars()
        .any(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | ':')))
    {
        return None;
    }
    Some(build_match(
        text,
        ComposerTriggerKind::SlashCommand,
        raw_query.to_owned(),
        raw_query.to_owned(),
        None,
        token_start,
        cursor_utf8,
    ))
}

fn parse_mention_prefix(raw_query: &str) -> (Option<MentionPrefix>, String) {
    let trimmed = raw_query.trim_start();
    if let Some((head, tail)) = trimmed.split_once(':') {
        let mapped = match head.to_ascii_lowercase().as_str() {
            "capability" | "capabilities" => Some(MentionPrefix::Capability),
            "skill" | "skills" => Some(MentionPrefix::Skill),
            "app" | "apps" => Some(MentionPrefix::App),
            "file" | "files" => Some(MentionPrefix::File),
            "thread" | "threads" => Some(MentionPrefix::Thread),
            _ => None,
        };
        if let Some(prefix) = mapped {
            return (Some(prefix), tail.trim_start().to_owned());
        }
    }
    (None, trimmed.to_owned())
}

fn find_token_start(text: &str, cursor_utf8: usize) -> usize {
    for (idx, ch) in text[..cursor_utf8].char_indices().rev() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '(') {
            return idx + ch.len_utf8();
        }
    }
    0
}

fn is_trigger_boundary_before(text: &str, utf8_idx: usize) -> bool {
    if utf8_idx == 0 {
        return true;
    }
    text[..utf8_idx]
        .chars()
        .next_back()
        .is_some_and(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '('))
}

fn is_slash_boundary_before(text: &str, utf8_idx: usize) -> bool {
    if utf8_idx == 0 {
        return true;
    }
    text[..utf8_idx]
        .chars()
        .next_back()
        .is_some_and(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r'))
}

fn is_currency_amount_query(query: &str) -> bool {
    let Some(first) = query.chars().next() else {
        return false;
    };
    first.is_ascii_digit()
}

fn build_match(
    text: &str,
    kind: ComposerTriggerKind,
    query: String,
    raw_query: String,
    prefix: Option<MentionPrefix>,
    start_utf8: usize,
    end_utf8: usize,
) -> ComposerTriggerMatch {
    ComposerTriggerMatch {
        kind,
        query,
        raw_query,
        prefix,
        range_start_utf8: start_utf8 as u32,
        range_end_utf8: end_utf8 as u32,
        range_start_utf16: utf8_to_utf16(&text[..start_utf8]) as u32,
        range_end_utf16: utf8_to_utf16(&text[..end_utf8]) as u32,
    }
}

fn utf8_to_utf16(slice: &str) -> usize {
    slice.chars().map(char::len_utf16).sum()
}

fn utf16_to_utf8_clamped(text: &str, target_utf16: usize) -> usize {
    let mut utf16 = 0usize;
    for (utf8_idx, ch) in text.char_indices() {
        if utf16 >= target_utf16 {
            return utf8_idx;
        }
        let next = utf16 + ch.len_utf16();
        if next > target_utf16 {
            // Caret landed inside a UTF-16 surrogate pair: clamp cleanly to char start.
            return utf8_idx;
        }
        utf16 = next;
    }
    text.len()
}

fn clamp_to_char_boundary(text: &str, mut idx: usize) -> usize {
    if idx >= text.len() {
        return text.len();
    }
    while idx > 0 && !text.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}
