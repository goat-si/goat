//! Strictly linear O(N) display-math block splitter and currency-safe inline LaTeX math extractor.
//!
//! Supports:
//! - Block display math: `$$...$$` and `\[...\]` (single-line and multi-line, preserving raw LaTeX
//!   escapes such as `\,`, `\\`, `\{`, `\_`, outside fenced code blocks).
//! - Inline math: `$...$`, `$$...$$`, `\(...\)`, `\[...\]` with strict currency safety so
//!   `$100-$200`, `$10/$20`, `$100–$200`, `$5 and $10`, `$100-$200($x^2$)`, `$100은($x$)`,
//!   `$10/$mo`, `$100-$USD` are NEVER hijacked.

use crate::details::{is_closing_fence, match_opening_fence};
use crate::span::Span;
use std::ops::Range;

mod inline;
pub(crate) use inline::{rich_text_without_math, split_inline_math};

/// A LaTeX math expression extracted from inline prose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MathRange {
    /// `true` for `$$...$$` or `\[...\]`, `false` for inline `$...$` or `\(...\)`.
    pub display_mode: bool,
    /// Uncorrupted inner LaTeX source with outer delimiters stripped.
    pub tex: String,
    /// Range of the expression in `RichInlineText::text`.
    pub display: Span,
    /// Range of the delimited expression in the original Markdown source.
    pub source: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MathSegment {
    Markdown {
        start: usize,
        end: usize,
    },
    MathBlock {
        full_start: usize,
        full_end: usize,
        tex: String,
        raw: String,
        closed: bool,
    },
}

#[derive(Clone, Copy)]
struct LineSlice {
    start: usize,
    end: usize,
}

fn collect_lines(bytes: &[u8], range: Range<usize>) -> Vec<LineSlice> {
    let mut lines = Vec::new();
    let mut pos = range.start;
    while pos < range.end {
        let start = pos;
        let mut end = pos;
        while end < range.end && bytes[end] != b'\n' && bytes[end] != b'\r' {
            end += 1;
        }
        let next = if end >= range.end {
            range.end
        } else if bytes[end] == b'\r' && end + 1 < range.end && bytes[end + 1] == b'\n' {
            end + 2
        } else {
            end + 1
        };
        lines.push(LineSlice { start, end });
        pos = next;
    }
    lines
}

fn trim_end_spaces_tabs(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|&b| b != b' ' && b != b'\t')
        .map_or(0, |i| i + 1);
    &bytes[..end]
}

fn is_escaped_suffix(bytes: &[u8], suffix_start: usize) -> bool {
    let mut slashes = 0usize;
    let mut i = suffix_start;
    while i > 0 && bytes[i - 1] == b'\\' {
        slashes += 1;
        i -= 1;
    }
    slashes % 2 == 1
}

fn ends_with_unescaped_dollars(trimmed_end: &[u8]) -> bool {
    trimmed_end.len() >= 2
        && trimmed_end.ends_with(b"$$")
        && !is_escaped_suffix(trimmed_end, trimmed_end.len() - 2)
}

fn ends_with_unescaped_bracket(trimmed_end: &[u8]) -> bool {
    trimmed_end.len() >= 2
        && trimmed_end.ends_with(b"\\]")
        && !is_escaped_suffix(trimmed_end, trimmed_end.len() - 2)
}

/// Returns `true` if `bytes` contains an unescaped 2-byte delimiter (`$$` or `\]`).
fn contains_unescaped_delim(bytes: &[u8], delim: &[u8; 2]) -> bool {
    if bytes.len() < 2 {
        return false;
    }
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == delim[0] && bytes[i + 1] == delim[1] && !is_escaped_suffix(bytes, i) {
            return true;
        }
        i += 1;
    }
    false
}

/// Splits standalone display math blocks (`$$...$$` and `\[...\]`) out of `src[range]` in
/// strictly O(N) time, skipping fenced code blocks.
pub(crate) fn split_display_math(src: &str, range: Range<usize>) -> Vec<MathSegment> {
    let slice = &src[range.clone()];
    if !slice.contains("$$") && !slice.contains("\\[") {
        return if range.is_empty() {
            Vec::new()
        } else {
            vec![MathSegment::Markdown {
                start: range.start,
                end: range.end,
            }]
        };
    }

    let bytes = src.as_bytes();
    let lines = collect_lines(bytes, range.clone());
    if lines.is_empty() {
        return Vec::new();
    }

    // Track fenced code blocks so closing indices never match inside a fence.
    let mut in_fence = vec![false; lines.len()];
    let mut active_fence: Option<(u8, usize)> = None;
    for (idx, line) in lines.iter().enumerate() {
        let lb = &bytes[line.start..line.end];
        if let Some((fc, flen)) = active_fence {
            in_fence[idx] = true;
            if is_closing_fence(lb, fc, flen) {
                active_fence = None;
            }
        } else if let Some(fence) = match_opening_fence(lb) {
            in_fence[idx] = true;
            active_fence = Some(fence);
        }
    }

    // Precompute next closing line index for `$$`, `\]`, and next fenced code barrier in O(N).
    let mut next_dollar_close = vec![usize::MAX; lines.len() + 1];
    let mut next_bracket_close = vec![usize::MAX; lines.len() + 1];
    let mut next_fence_line = vec![usize::MAX; lines.len() + 1];
    for idx in (0..lines.len()).rev() {
        next_dollar_close[idx] = next_dollar_close[idx + 1];
        next_bracket_close[idx] = next_bracket_close[idx + 1];
        next_fence_line[idx] = next_fence_line[idx + 1];
        if in_fence[idx] {
            next_fence_line[idx] = idx;
        } else {
            let trimmed = trim_end_spaces_tabs(&bytes[lines[idx].start..lines[idx].end]);
            if ends_with_unescaped_dollars(trimmed) {
                next_dollar_close[idx] = idx;
            }
            if ends_with_unescaped_bracket(trimmed) {
                next_bracket_close[idx] = idx;
            }
        }
    }

    let mut segments = Vec::new();
    let mut md_start: Option<usize> = None;
    let mut i = 0usize;
    while i < lines.len() {
        if !in_fence[i]
            && let Some((math_seg, next_i)) = try_match_display_math_block(
                src,
                &lines,
                i,
                &next_dollar_close,
                &next_bracket_close,
                &next_fence_line,
            )
        {
            if let Some(s) = md_start.take() {
                segments.push(MathSegment::Markdown {
                    start: s,
                    end: lines[i].start,
                });
            }
            segments.push(math_seg);
            i = next_i;
            continue;
        }
        if md_start.is_none() {
            md_start = Some(lines[i].start);
        }
        i += 1;
    }
    if let Some(s) = md_start {
        segments.push(MathSegment::Markdown {
            start: s,
            end: range.end,
        });
    }
    segments
}

fn try_match_display_math_block(
    src: &str,
    lines: &[LineSlice],
    start_idx: usize,
    next_dollar_close: &[usize],
    next_bracket_close: &[usize],
    next_fence_line: &[usize],
) -> Option<(MathSegment, usize)> {
    let bytes = src.as_bytes();
    let first = lines[start_idx];
    let lb = &bytes[first.start..first.end];
    let lead = lb.iter().take_while(|&&b| b == b' ').count();
    if lead > 3 {
        return None;
    }
    let rest = &lb[lead..];
    let (is_dollar, after_open) = if let Some(after) = rest.strip_prefix(b"$$") {
        (true, after)
    } else if let Some(after) = rest.strip_prefix(b"\\[") {
        (false, after)
    } else {
        return None;
    };
    let close_delim: &[u8; 2] = if is_dollar { b"$$" } else { b"\\]" };

    // Single-line `$$ expr $$` or `\[ expr \]`.
    let trimmed_after = trim_end_spaces_tabs(after_open);
    let single_closed = if is_dollar {
        ends_with_unescaped_dollars(trimmed_after)
    } else {
        ends_with_unescaped_bracket(trimmed_after)
    };
    if single_closed {
        let inner_bytes = &trimmed_after[..trimmed_after.len() - 2];
        // Two inline display-math formulas on one line (`$$a$$ and $$b$$`) stay inline prose.
        if contains_unescaped_delim(inner_bytes, close_delim) {
            return None;
        }
        let inner_str = std::str::from_utf8(inner_bytes).ok()?.trim();
        if !inner_str.is_empty() {
            return Some((
                MathSegment::MathBlock {
                    full_start: first.start + lead,
                    full_end: first.end,
                    tex: inner_str.to_string(),
                    raw: src[first.start + lead..first.end].to_string(),
                    closed: true,
                },
                start_idx + 1,
            ));
        }
        return None;
    }

    // If the opening line already closes inline and has trailing prose (e.g.
    // `$$E = mc^2$$는 아인슈타인의 공식입니다.`), keep it as a paragraph for inline math.
    if contains_unescaped_delim(trimmed_after, close_delim) {
        return None;
    }

    // Multi-line block: require a closing line before any fenced code block so an unclosed
    // opener never swallows subsequent fences or prose.
    let close_idx = if is_dollar {
        next_dollar_close[start_idx + 1]
    } else {
        next_bracket_close[start_idx + 1]
    };
    if close_idx == usize::MAX
        || close_idx >= lines.len()
        || close_idx >= next_fence_line[start_idx + 1]
    {
        return None;
    }

    let mut body_lines: Vec<&str> = Vec::new();
    let after_str = std::str::from_utf8(after_open).ok()?;
    if !after_str.trim().is_empty() {
        body_lines.push(after_str.trim_start());
    }
    for line in &lines[start_idx + 1..close_idx] {
        body_lines.push(&src[line.start..line.end]);
    }
    let close_line = lines[close_idx];
    let close_trimmed = trim_end_spaces_tabs(&bytes[close_line.start..close_line.end]);
    let before_close = std::str::from_utf8(&close_trimmed[..close_trimmed.len() - 2]).ok()?;
    if !before_close.trim().is_empty() {
        body_lines.push(before_close);
    }
    let tex = body_lines.join("\n").trim().to_string();
    if tex.is_empty() {
        return None;
    }
    let full_start = first.start + lead;
    let full_end = close_line.end;
    Some((
        MathSegment::MathBlock {
            full_start,
            full_end,
            tex,
            raw: src[full_start..full_end].to_string(),
            closed: true,
        },
        close_idx + 1,
    ))
}
