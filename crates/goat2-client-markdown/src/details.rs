//! Strictly linear O(N) `<details><summary>...</summary>...</details>` fold splitter.
//!
//! Matches `apps/mobile-android/.../MarkdownDetailsParser.kt` and RN `markdownDetails.ts`:
//! - Only block-level `<details>` at the start of a line (0..=3 leading spaces) opens a fold.
//! - Ignores tags inside fenced code blocks, HTML comments (`<!-- ... -->`), and inline code spans.
//! - Tracks nested `<details>` depth (capped at [MAX_DETAILS_NESTING]) so inner `</details>` does
//!   not prematurely close an outer fold.
//! - Detects boolean `open` attribute safely (ignoring `open` inside quoted attribute values).
//! - Extracts and entity-decodes `<summary>...</summary>` while preserving exact source byte
//!   offsets for both the summary and the fold body.

use crate::entities::decode_html_entity;
use std::collections::HashMap;
use std::ops::Range;

/// Maximum `<details>` fold nesting depth parsed into structured nodes.
pub const MAX_DETAILS_NESTING: usize = 16;

const BACKTICK: u8 = b'\x60';

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DetailSegment {
    Markdown {
        start: usize,
        end: usize,
    },
    Details {
        full_start: usize,
        full_end: usize,
        open: bool,
        closed: bool,
        summary: Option<String>,
        summary_inner_range: Option<(usize, usize)>,
        body_start: usize,
        body_end: usize,
    },
}

#[derive(Clone, Copy, Debug)]
struct FoldMatch {
    start: usize,
    open_tag_end: usize,
    open: bool,
    end: usize,
    close_tag_len: usize,
}

/// Checks for a CommonMark opening fence (` ``` ` or `~~~`, 0..=3 leading spaces).
pub(crate) fn match_opening_fence(line: &[u8]) -> Option<(u8, usize)> {
    let lead = line.iter().take_while(|&&b| b == b' ').count();
    if lead > 3 {
        return None;
    }
    let rest = &line[lead..];
    let first = *rest.first()?;
    if first != BACKTICK && first != b'~' {
        return None;
    }
    let count = rest.iter().take_while(|&&b| b == first).count();
    if count < 3 {
        return None;
    }
    if first == BACKTICK && rest[count..].contains(&BACKTICK) {
        return None;
    }
    Some((first, count))
}

/// Checks for a CommonMark closing fence (0..=3 leading spaces, `>= min_len` of `fence_char`,
/// followed only by spaces or tabs).
pub(crate) fn is_closing_fence(line: &[u8], fence_char: u8, min_len: usize) -> bool {
    let lead = line.iter().take_while(|&&b| b == b' ').count();
    if lead > 3 {
        return false;
    }
    let rest = &line[lead..];
    let count = rest.iter().take_while(|&&b| b == fence_char).count();
    if count < min_len {
        return false;
    }
    rest[count..].iter().all(|&b| b == b' ' || b == b'\t')
}

/// Splits top-level `<details>` folds out of `src[range]` in strictly O(N) time.
pub(crate) fn split_details(src: &str, range: Range<usize>) -> Vec<DetailSegment> {
    let slice = &src[range.clone()];
    if !contains_details_ascii_ci(slice.as_bytes()) {
        return if range.is_empty() {
            Vec::new()
        } else {
            vec![DetailSegment::Markdown {
                start: range.start,
                end: range.end,
            }]
        };
    }

    let folds = find_top_level_folds(src, range.clone());
    if folds.is_empty() {
        return vec![DetailSegment::Markdown {
            start: range.start,
            end: range.end,
        }];
    }

    let mut segments = Vec::new();
    let mut cursor = range.start;
    for fold in folds {
        if fold.start > cursor {
            segments.push(DetailSegment::Markdown {
                start: cursor,
                end: fold.start,
            });
        }
        let raw_body_start = fold.open_tag_end;
        let raw_body_end = fold.end.saturating_sub(fold.close_tag_len);
        let (summary, summary_inner_range, body_start) =
            extract_summary(src, raw_body_start, raw_body_end);
        segments.push(DetailSegment::Details {
            full_start: fold.start,
            full_end: fold.end,
            open: fold.open,
            closed: fold.close_tag_len > 0,
            summary,
            summary_inner_range,
            body_start,
            body_end: raw_body_end,
        });
        cursor = fold.end;
    }
    if cursor < range.end {
        segments.push(DetailSegment::Markdown {
            start: cursor,
            end: range.end,
        });
    }
    segments
}

fn contains_details_ascii_ci(bytes: &[u8]) -> bool {
    if bytes.len() < 8 {
        return false;
    }
    for i in 0..=bytes.len() - 8 {
        if bytes[i] == b'<' && bytes[i + 1..i + 8].eq_ignore_ascii_case(b"details") {
            return true;
        }
    }
    false
}

fn find_top_level_folds(src: &str, range: Range<usize>) -> Vec<FoldMatch> {
    let bytes = src.as_bytes();
    let mut folds = Vec::new();
    let mut depth = 0usize;
    let mut current_start: Option<usize> = None;
    let mut current_open_end = 0usize;
    let mut current_open = false;

    let mut active_fence: Option<(u8, usize)> = None;
    let mut in_html_comment = false;

    let mut pos = range.start;
    while pos < range.end {
        let line_start = pos;
        let mut line_end = pos;
        while line_end < range.end && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
            line_end += 1;
        }
        let next_pos = if line_end >= range.end {
            range.end
        } else if bytes[line_end] == b'\r'
            && line_end + 1 < range.end
            && bytes[line_end + 1] == b'\n'
        {
            line_end + 2
        } else {
            line_end + 1
        };
        let line = &bytes[line_start..line_end];
        pos = next_pos;

        if let Some((fc, flen)) = active_fence {
            if is_closing_fence(line, fc, flen) {
                active_fence = None;
            }
            continue;
        }
        if let Some(fence) = match_opening_fence(line) {
            active_fence = Some(fence);
            continue;
        }

        if in_html_comment {
            if let Some(close_rel) = find_subslice(line, b"-->") {
                in_html_comment = false;
                let after = close_rel + 3;
                if depth > 0 && after < line.len() && line[after..].contains(&b'<') {
                    let res = scan_line_tags(
                        &line[after..],
                        line_start + after,
                        false,
                        depth,
                        current_start,
                        current_open_end,
                        current_open,
                        &mut folds,
                    );
                    depth = res.depth;
                    current_start = res.current_start;
                    current_open_end = res.current_open_end;
                    current_open = res.current_open;
                    in_html_comment = res.opened_comment;
                }
            }
            continue;
        }

        let block_open_here = depth == 0 && open_details_tag_at_line_start(line);
        if depth == 0 && !block_open_here {
            let trimmed = trim_start_spaces_tabs(line);
            if trimmed.starts_with(b"<!--") && find_subslice(&trimmed[4..], b"-->").is_none() {
                in_html_comment = true;
            }
            continue;
        }

        let res = scan_line_tags(
            line,
            line_start,
            block_open_here,
            depth,
            current_start,
            current_open_end,
            current_open,
            &mut folds,
        );
        depth = res.depth;
        current_start = res.current_start;
        current_open_end = res.current_open_end;
        current_open = res.current_open;
        in_html_comment = res.opened_comment;
    }

    if depth > 0
        && let Some(start) = current_start
    {
        folds.push(FoldMatch {
            start,
            open_tag_end: current_open_end,
            open: current_open,
            end: range.end,
            close_tag_len: 0,
        });
    }
    folds
}

fn trim_start_spaces_tabs(line: &[u8]) -> &[u8] {
    let lead = line
        .iter()
        .take_while(|&&b| b == b' ' || b == b'\t')
        .count();
    &line[lead..]
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn open_details_tag_at_line_start(line: &[u8]) -> bool {
    let lead = line.iter().take_while(|&&b| b == b' ').count();
    if lead > 3 {
        return false;
    }
    let rest = &line[lead..];
    if rest.len() < 9 || rest[0] != b'<' || !rest[1..8].eq_ignore_ascii_case(b"details") {
        return false;
    }
    let after_name = rest[8];
    if !matches!(after_name, b'>' | b' ' | b'\t' | b'/') {
        return false;
    }
    find_tag_close(rest, 0).is_some()
}

/// Finds the closing `>` of a tag starting at `line[start] == b'<'`, respecting single/double
/// quotes and aborting on another `<` outside quotes.
fn find_tag_close(line: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut quote: Option<u8> = None;
    while i < line.len() {
        let b = line[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'<' => return None,
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

/// Computes sorted, disjoint inline backtick code span ranges within `line` in strictly O(N) time.
fn inline_code_ranges(line: &[u8]) -> Vec<(usize, usize)> {
    if !line.contains(&BACKTICK) {
        return Vec::new();
    }
    let mut by_len: HashMap<usize, (Vec<usize>, usize)> = HashMap::new();
    let mut i = 0;
    while i < line.len() {
        if line[i] == BACKTICK {
            let s = i;
            while i < line.len() && line[i] == BACKTICK {
                i += 1;
            }
            by_len.entry(i - s).or_default().0.push(s);
        } else {
            i += 1;
        }
    }
    let mut ranges = Vec::new();
    let mut pos = 0;
    while pos < line.len() {
        if line[pos] == BACKTICK {
            let s = pos;
            while pos < line.len() && line[pos] == BACKTICK {
                pos += 1;
            }
            let width = pos - s;
            if let Some((runs, cur)) = by_len.get_mut(&width) {
                while *cur < runs.len() && runs[*cur] < pos {
                    *cur += 1;
                }
                if let Some(&close) = runs.get(*cur) {
                    ranges.push((s, close + width));
                    pos = close + width;
                }
            }
        } else {
            pos += 1;
        }
    }
    ranges
}

fn inside_ranges(index: usize, ranges: &[(usize, usize)]) -> bool {
    let pos = ranges.partition_point(|&(_, end)| end <= index);
    ranges
        .get(pos)
        .is_some_and(|&(start, end)| index >= start && index < end)
}

fn has_open_attribute(tag: &[u8]) -> bool {
    // Strip tag name `<details` and trailing `>`, and ignore quoted attribute values.
    if tag.len() < 9 {
        return false;
    }
    let inner = &tag[8..tag.len().saturating_sub(1)];
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut prev_ws = false;
    while i < inner.len() {
        let b = inner[i];
        match quote {
            Some(q) if b == q => {
                quote = None;
                prev_ws = false;
                i += 1;
            }
            Some(_) => {
                i += 1;
            }
            None if b == b'"' || b == b'\'' => {
                quote = Some(b);
                prev_ws = false;
                i += 1;
            }
            None if b.is_ascii_whitespace() => {
                prev_ws = true;
                i += 1;
            }
            None => {
                if prev_ws && inner[i..].len() >= 4 && inner[i..i + 4].eq_ignore_ascii_case(b"open")
                {
                    let after = inner.get(i + 4).copied();
                    if after.is_none_or(|c| !c.is_ascii_alphanumeric() && c != b'_' && c != b'-') {
                        return true;
                    }
                }
                prev_ws = false;
                i += 1;
            }
        }
    }
    false
}

struct LineScanResult {
    depth: usize,
    current_start: Option<usize>,
    current_open_end: usize,
    current_open: bool,
    opened_comment: bool,
}

#[allow(clippy::too_many_arguments)] // -- internal line-scanner state threading keeps allocation-free O(N) scan
fn scan_line_tags(
    line: &[u8],
    base_offset: usize,
    allow_block_open_at_zero: bool,
    mut depth: usize,
    mut current_start: Option<usize>,
    mut current_open_end: usize,
    mut current_open: bool,
    folds: &mut Vec<FoldMatch>,
) -> LineScanResult {
    let code_ranges = inline_code_ranges(line);
    let mut opened_comment = false;
    let mut i = 0usize;
    while i < line.len() {
        if line[i] != b'<' {
            i += 1;
            continue;
        }
        if inside_ranges(i, &code_ranges) {
            i += 1;
            continue;
        }
        if line[i..].starts_with(b"<!--") {
            if let Some(close_rel) = find_subslice(&line[i + 4..], b"-->") {
                i = i + 4 + close_rel + 3;
                continue;
            }
            opened_comment = true;
            break;
        }
        let Some(close_idx) = find_tag_close(line, i) else {
            i += 1;
            continue;
        };
        let tag = &line[i..=close_idx];
        let tag_start = i;
        i = close_idx + 1;

        let (is_closing, name_start) = if tag.get(1) == Some(&b'/') {
            (true, 2)
        } else {
            (false, 1)
        };
        if tag.len() < name_start + 7
            || !tag[name_start..name_start + 7].eq_ignore_ascii_case(b"details")
        {
            continue;
        }
        let after_name = tag.get(name_start + 7).copied();
        if !matches!(after_name, Some(b'>' | b' ' | b'\t' | b'/')) {
            continue;
        }

        let abs_start = base_offset + tag_start;
        if !is_closing {
            if depth == 0 {
                if !allow_block_open_at_zero
                    || tag_start > 3
                    || line[..tag_start].iter().any(|&b| b != b' ')
                {
                    continue;
                }
                current_start = Some(abs_start);
                current_open_end = abs_start + tag.len();
                current_open = has_open_attribute(tag);
            }
            depth += 1;
        } else if depth > 0 {
            depth -= 1;
            if depth == 0
                && let Some(start) = current_start.take()
            {
                folds.push(FoldMatch {
                    start,
                    open_tag_end: current_open_end,
                    open: current_open,
                    end: abs_start + tag.len(),
                    close_tag_len: tag.len(),
                });
                current_open_end = 0;
                current_open = false;
            }
        }
    }
    LineScanResult {
        depth,
        current_start,
        current_open_end,
        current_open,
        opened_comment,
    }
}

/// Extracts an optional leading `<summary ...>...</summary>` block from `src[body_start..body_end]`.
fn extract_summary(
    src: &str,
    body_start: usize,
    body_end: usize,
) -> (Option<String>, Option<(usize, usize)>, usize) {
    let bytes = src.as_bytes();
    let mut p = body_start;
    while p < body_end && bytes[p].is_ascii_whitespace() {
        p += 1;
    }
    let rest = &bytes[p..body_end];
    if rest.len() < 9 || rest[0] != b'<' || !rest[1..8].eq_ignore_ascii_case(b"summary") {
        return (None, None, body_start);
    }
    if !matches!(rest[8], b'>' | b' ' | b'\t' | b'/') {
        return (None, None, body_start);
    }
    let Some(open_close) = find_tag_close(rest, 0) else {
        return (None, None, body_start);
    };
    let inner_start = p + open_close + 1;
    // Find closing `</summary...>` case-insensitively.
    let mut scan = inner_start;
    while scan + 10 <= body_end {
        if bytes[scan] == b'<'
            && bytes[scan + 1] == b'/'
            && bytes[scan + 2..scan + 9].eq_ignore_ascii_case(b"summary")
        {
            let mut end_tag = scan + 9;
            while end_tag < body_end && bytes[end_tag].is_ascii_whitespace() {
                end_tag += 1;
            }
            if end_tag < body_end && bytes[end_tag] == b'>' {
                let raw_inner = &src[inner_start..scan];
                let decoded = decode_summary_text(raw_inner);
                let trimmed = decoded.trim().to_string();
                let summary = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                };
                return (summary, Some((inner_start, scan)), end_tag + 1);
            }
        }
        scan += 1;
    }
    (None, None, body_start)
}

fn decode_summary_text(raw: &str) -> String {
    // Strip inline HTML tags (`<b>...</b>`) and decode HTML entities.
    let bytes = raw.as_bytes();
    let mut stripped = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(close) = find_tag_close(bytes, i)
        {
            i = close + 1;
            continue;
        }
        if let Some(ch) = raw[i..].chars().next() {
            stripped.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    // Decode HTML entities.
    let sb = stripped.as_bytes();
    let mut out = String::with_capacity(stripped.len());
    let mut j = 0;
    let mut copied = 0;
    while j < sb.len() {
        if sb[j] == b'&'
            && let Some((decoded, consumed)) = decode_html_entity(&stripped[j..])
        {
            out.push_str(&stripped[copied..j]);
            out.push_str(&decoded);
            j += consumed;
            copied = j;
            continue;
        }
        j += 1;
    }
    out.push_str(&stripped[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_details_and_ignores_fences_comments_and_inline_code() {
        let doc = concat!(
            "Intro\n\n",
            "```html\n<details><summary>Code</summary>x</details>\n```\n\n",
            "<!-- <details><summary>Comment</summary> -->\n\n",
            "Inline `<details>` stays text.\n\n",
            "<details open>\n<summary>세부 &amp; 항목</summary>\n\nBody **bold**\n\n</details>\n\n",
            "Outro\n",
        );
        let segs = split_details(doc, 0..doc.len());
        assert_eq!(segs.len(), 3);
        assert!(matches!(segs[0], DetailSegment::Markdown { .. }));
        match &segs[1] {
            DetailSegment::Details {
                open,
                closed,
                summary,
                body_start,
                body_end,
                ..
            } => {
                assert!(*open);
                assert!(*closed);
                assert_eq!(summary.as_deref(), Some("세부 & 항목"));
                assert_eq!(doc[*body_start..*body_end].trim(), "Body **bold**");
            }
            other => panic!("expected Details, got {other:?}"),
        }
        assert!(matches!(segs[2], DetailSegment::Markdown { .. }));
    }

    #[test]
    fn open_attribute_ignores_quoted_values() {
        assert!(!has_open_attribute(b"<details data-state=\"open\">"));
        assert!(!has_open_attribute(b"<details data-open=\"true\">"));
        assert!(has_open_attribute(b"<details open>"));
        assert!(has_open_attribute(b"<details class=\"x\" OPEN>"));
    }
}
