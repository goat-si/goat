// Parity-Pair: packages/goat2-client/src/shared/threadSearch.ts
//! In-thread plain-text stripping, case/apostrophe folding, UTF-16 highlight spans & excerpts.
//!
//! Strictly O(n) linear scanning (zero super-linear regexes) matching:
//! - RN `apps/mobile/src/features/conversation-find/{conversationFindMatches.ts,conversationFindLinks.ts}`
//! - `packages/goat2-client/src/shared/threadSearch.ts`
//! - iOS `ConversationFindModels.swift` & Android `ConversationFindModels.kt`

use serde::{Deserialize, Serialize};

pub const DEFAULT_EXCERPT_RADIUS: i32 = 32;
pub const PLAIN_CACHE_MAX_ENTRIES: usize = 2_000;
pub const PLAIN_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationFindEntry {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Utf16Span {
    pub start_utf16: i32,
    pub end_utf16: i32,
    pub length_utf16: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationFindExcerpt {
    pub before: String,
    pub match_text: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationFindMatch {
    pub entry_id: String,
    pub occurrence: i32,
    pub offset_utf16: i32,
    pub length_utf16: i32,
    pub excerpt: ConversationFindExcerpt,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchSnippet {
    pub text: String,
    pub highlights: Vec<Utf16Span>,
    pub clipped_start: bool,
    pub clipped_end: bool,
}

/// Clamps `text` to at most `max_utf16_units` UTF-16 code units without splitting a
/// UTF-8 scalar or UTF-16 surrogate pair (`BS-2` `clampUTF16Safely`).
pub fn clamp_utf16_safely(text: &str, max_utf16_units: usize) -> String {
    let mut units = 0usize;
    let mut byte_end = 0usize;
    for (idx, ch) in text.char_indices() {
        let len = ch.len_utf16();
        if units + len > max_utf16_units {
            break;
        }
        units += len;
        byte_end = idx + ch.len_utf8();
    }
    text[..byte_end].to_owned()
}

/// O(n) linear replacement of markdown image (`![alt](url)`) then link (`[label](url)`) targets,
/// matching `conversationFindLinks.ts::stripConversationLinkTargets` without quadratic backtracking.
pub fn strip_conversation_link_targets(markdown: &str) -> String {
    let without_images = replace_markdown_links(markdown, true);
    replace_markdown_links(&without_images, false)
}

fn replace_markdown_links(input: &str, image: bool) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return String::new();
    }

    // Precompute next `]` and `)` byte positions in a single right-to-left pass so every
    // lookup is O(1) and worst-case time is strictly O(n) even on adversarial `[[[[[[...` input.
    let mut next_bracket = vec![usize::MAX; len + 1];
    let mut next_paren = vec![usize::MAX; len + 1];
    let mut last_bracket = usize::MAX;
    let mut last_paren = usize::MAX;
    for idx in (0..len).rev() {
        if bytes[idx] == b']' {
            last_bracket = idx;
        }
        if bytes[idx] == b')' {
            last_paren = idx;
        }
        next_bracket[idx] = last_bracket;
        next_paren[idx] = last_paren;
    }

    let mut out = String::with_capacity(len);
    let mut copied_through = 0usize;
    let mut idx = 0usize;
    while idx < len {
        let matched_open = if image {
            bytes[idx] == b'!' && idx + 1 < len && bytes[idx + 1] == b'['
        } else {
            bytes[idx] == b'['
        };
        if matched_open {
            let label_start = idx + if image { 2 } else { 1 };
            let label_end = if label_start <= len {
                next_bracket[label_start]
            } else {
                usize::MAX
            };
            let min_label_end = if image { label_start } else { label_start + 1 };
            if label_end != usize::MAX
                && label_end >= min_label_end
                && label_end + 1 < len
                && bytes[label_end + 1] == b'('
            {
                let target_start = label_end + 2;
                let target_end = if target_start <= len {
                    next_paren[target_start]
                } else {
                    usize::MAX
                };
                if target_end != usize::MAX {
                    out.push_str(&input[copied_through..idx]);
                    out.push_str(&input[label_start..label_end]);
                    idx = target_end + 1;
                    copied_through = idx;
                    continue;
                }
            }
        }
        idx += 1;
    }
    if copied_through == 0 {
        return input.to_owned();
    }
    out.push_str(&input[copied_through..]);
    out
}

/// Strips lightweight markdown chrome so in-thread find matches what the reader sees:
/// fence delimiter lines (` ``` ` / `~~~`), image/link targets, leading heading/quote markers,
/// and emphasis/code ticks (`**`, `__`, `~~`, `` ` ``).
pub fn plain_find_text(markdown: &str) -> String {
    if markdown.is_empty() {
        return String::new();
    }
    let without_fences = strip_fence_delimiter_lines(markdown);
    let without_links = strip_conversation_link_targets(&without_fences);
    let without_block_markers = strip_heading_and_quote_prefixes(&without_links);
    strip_emphasis_tokens(&without_block_markers)
}

fn strip_fence_delimiter_lines(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut start = 0usize;
    let bytes = input.as_bytes();
    while start < bytes.len() {
        let line_end = match bytes[start..].iter().position(|&b| b == b'\n') {
            Some(rel) => start + rel + 1,
            None => bytes.len(),
        };
        let line = &input[start..line_end];
        let trimmed_ws = line.trim_start_matches([' ', '\t']);
        if !(trimmed_ws.starts_with("```") || trimmed_ws.starts_with("~~~")) {
            out.push_str(line);
        }
        start = line_end;
    }
    out
}

fn strip_heading_and_quote_prefixes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut start = 0usize;
    let bytes = input.as_bytes();
    while start < bytes.len() {
        let line_end = match bytes[start..].iter().position(|&b| b == b'\n') {
            Some(rel) => start + rel + 1,
            None => bytes.len(),
        };
        let line = &input[start..line_end];
        let stripped = strip_single_heading_or_quote_prefix(line);
        out.push_str(stripped);
        start = line_end;
    }
    out
}

fn strip_single_heading_or_quote_prefix(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    // Match `^[ \t]{0,3}`
    while i < bytes.len() && i < 3 && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    if i >= bytes.len() {
        return line;
    }
    // Match `>[ \t]?`
    if bytes[i] == b'>' {
        let mut after = i + 1;
        if after < bytes.len() && matches!(bytes[after], b' ' | b'\t') {
            after += 1;
        }
        return &line[after..];
    }
    // Match `#{1,6}[ \t]+`
    if bytes[i] == b'#' {
        let hash_start = i;
        while i < bytes.len() && bytes[i] == b'#' && i - hash_start < 6 {
            i += 1;
        }
        let ws_start = i;
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i > ws_start {
            return &line[i..];
        }
    }
    line
}

fn strip_emphasis_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'`' {
            i += 1;
            continue;
        }
        if i + 1 < bytes.len()
            && ((b == b'*' && bytes[i + 1] == b'*')
                || (b == b'_' && bytes[i + 1] == b'_')
                || (b == b'~' && bytes[i + 1] == b'~'))
        {
            i += 2;
            continue;
        }
        let ch_len = input[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&input[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// UTF-16 offset-preserving case and apostrophe fold matching
/// `packages/goat2-client/src/shared/threadSearch.ts::foldThreadSearchCase`.
pub fn fold_thread_search_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{2018}' | '\u{2019}' => out.push('\''),
            'ς' | 'Σ' => out.push('σ'),
            'İ' => out.push('i'),
            _ => {
                let mut lowered = String::new();
                for lc in ch.to_lowercase() {
                    if lc == 'ς' {
                        lowered.push('σ');
                    } else {
                        lowered.push(lc);
                    }
                }
                let cleaned = lowered.replace("i\u{0307}", "i");
                if cleaned.encode_utf16().count() == ch.len_utf16() {
                    out.push_str(&cleaned);
                } else {
                    out.push(ch);
                }
            }
        }
    }
    out
}

/// Finds every non-overlapping occurrence of `query` in `text` and returns exact UTF-16 spans.
pub fn find_utf16_highlight_spans(text: &str, query: &str) -> Vec<Utf16Span> {
    if text.is_empty() || query.is_empty() {
        return Vec::new();
    }
    let folded_text: Vec<u16> = fold_thread_search_case(text).encode_utf16().collect();
    let folded_query: Vec<u16> = fold_thread_search_case(query).encode_utf16().collect();
    let qlen = folded_query.len();
    if qlen == 0 || folded_text.len() < qlen {
        return Vec::new();
    }

    let mut spans = Vec::new();
    let mut cursor = 0usize;
    let limit = folded_text.len() - qlen;
    while cursor <= limit {
        if folded_text[cursor..cursor + qlen] == folded_query[..] {
            if let (Ok(start_utf16), Ok(end_utf16), Ok(length_utf16)) = (
                i32::try_from(cursor),
                i32::try_from(cursor + qlen),
                i32::try_from(qlen),
            ) {
                spans.push(Utf16Span {
                    start_utf16,
                    end_utf16,
                    length_utf16,
                });
            }
            cursor += qlen;
        } else {
            cursor += 1;
        }
    }
    spans
}

/// Steps forward (`+1`) or backward (`-1`) across `count` matches with wrap-around at both ends.
pub fn step_find_index(current: i32, count: i32, delta: i32) -> i32 {
    if count <= 0 {
        return 0;
    }
    (i64::from(current) + i64::from(delta)).rem_euclid(i64::from(count)) as i32
}

/// Extracts a single-line contextual excerpt around a UTF-16 span without splitting scalars.
pub fn find_excerpt(
    plain: &str,
    offset_utf16: i32,
    length_utf16: i32,
    radius_utf16: i32,
) -> ConversationFindExcerpt {
    let total_utf16 = plain.encode_utf16().count();
    let radius = usize::try_from(radius_utf16.max(0)).unwrap_or(0);
    let match_start = usize::try_from(offset_utf16.max(0))
        .unwrap_or(0)
        .min(total_utf16);
    let match_len = usize::try_from(length_utf16.max(0)).unwrap_or(0);
    let match_end = match_start.saturating_add(match_len).min(total_utf16);
    let clip_start = match_start.saturating_sub(radius);
    let clip_end = match_end.saturating_add(radius).min(total_utf16);

    let start_byte = utf16_offset_to_byte_floor(plain, clip_start);
    let match_start_byte = utf16_offset_to_byte_floor(plain, match_start);
    let match_end_byte = utf16_offset_to_byte_ceil(plain, match_end);
    let end_byte = utf16_offset_to_byte_ceil(plain, clip_end);

    let mut before = String::new();
    if start_byte > 0 {
        before.push('…');
    }
    before.push_str(&flatten_whitespace(&plain[start_byte..match_start_byte]));

    let match_text = flatten_whitespace(&plain[match_start_byte..match_end_byte]);

    let mut after = flatten_whitespace(&plain[match_end_byte..end_byte]);
    if end_byte < plain.len() {
        after.push('…');
    }

    ConversationFindExcerpt {
        before,
        match_text,
        after,
    }
}

/// Extracts a bounded snippet centered on the first match (if any) and returns exact UTF-16
/// highlight spans relative to the returned `snippet.text`.
pub fn extract_snippet_with_highlights(text: &str, query: &str, radius_utf16: i32) -> MatchSnippet {
    let total_utf16 = text.encode_utf16().count();
    let radius = usize::try_from(radius_utf16.max(0)).unwrap_or(0);
    let raw_spans = find_utf16_highlight_spans(text, query);

    let (clip_start, clip_end) = match raw_spans.first() {
        Some(first) => {
            let start = usize::try_from(first.start_utf16.max(0))
                .unwrap_or(0)
                .saturating_sub(radius);
            let end = usize::try_from(first.end_utf16.max(0))
                .unwrap_or(0)
                .saturating_add(radius)
                .min(total_utf16);
            (start, end)
        }
        None => {
            let window = radius.saturating_mul(2).max(1);
            (0, window.min(total_utf16))
        }
    };

    let start_byte = utf16_offset_to_byte_floor(text, clip_start);
    let end_byte = utf16_offset_to_byte_ceil(text, clip_end);
    let clipped_start = start_byte > 0;
    let clipped_end = end_byte < text.len();

    let mut snippet = String::new();
    if clipped_start {
        snippet.push('…');
    }
    snippet.push_str(&flatten_whitespace(&text[start_byte..end_byte]));
    if clipped_end {
        snippet.push('…');
    }

    let flattened_query = flatten_whitespace(query);
    let highlights = if flattened_query.trim().is_empty() {
        Vec::new()
    } else {
        find_utf16_highlight_spans(&snippet, &flattened_query)
    };
    MatchSnippet {
        text: snippet,
        highlights,
        clipped_start,
        clipped_end,
    }
}

/// Finds every occurrence of `query` across `entries` in conversation order.
pub fn find_conversation_matches(
    entries: &[ConversationFindEntry],
    query: &str,
) -> Vec<ConversationFindMatch> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for entry in entries {
        if entry.text.is_empty() {
            continue;
        }
        let plain = plain_find_text(&entry.text);
        let spans = find_utf16_highlight_spans(&plain, query);
        for (occ, span) in spans.into_iter().enumerate() {
            if let Ok(occurrence) = i32::try_from(occ) {
                let excerpt = find_excerpt(
                    &plain,
                    span.start_utf16,
                    span.length_utf16,
                    DEFAULT_EXCERPT_RADIUS,
                );
                matches.push(ConversationFindMatch {
                    entry_id: entry.id.clone(),
                    occurrence,
                    offset_utf16: span.start_utf16,
                    length_utf16: span.length_utf16,
                    excerpt,
                });
            }
        }
    }
    matches
}

fn flatten_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

fn utf16_offset_to_byte_floor(text: &str, target_utf16: usize) -> usize {
    let mut units = 0usize;
    for (idx, ch) in text.char_indices() {
        if units >= target_utf16 {
            return idx;
        }
        let next = units + ch.len_utf16();
        if next > target_utf16 {
            return idx;
        }
        units = next;
    }
    text.len()
}

fn utf16_offset_to_byte_ceil(text: &str, target_utf16: usize) -> usize {
    let mut units = 0usize;
    for (idx, ch) in text.char_indices() {
        if units >= target_utf16 {
            return idx;
        }
        units += ch.len_utf16();
        if units >= target_utf16 {
            return idx + ch.len_utf8();
        }
    }
    text.len()
}
