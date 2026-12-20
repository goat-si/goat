//! Strictly linear O(N) display-math block splitter and currency-safe inline LaTeX math extractor.
//!
//! Supports:
//! - Block display math: `$$...$$` and `\[...\]` (single-line and multi-line, preserving raw LaTeX
//!   escapes such as `\,`, `\\`, `\{`, `\_`, outside fenced code blocks).
//! - Inline math: `$...$`, `$$...$$`, `\(...\)`, `\[...\]` with strict currency safety so
//!   `$100-$200`, `$10/$20`, `$100–$200`, `$5 and $10`, `$100-$200($x^2$)`, `$100은($x$)`,
//!   `$10/$mo`, `$100-$USD` are NEVER hijacked.

use crate::details::{is_closing_fence, match_opening_fence};
use crate::entities::decode_html_entity;
use crate::inline::is_currency_safe_inline_dollar;
use crate::model::{RichText, RunKind};
use crate::rich::{RichInlineRun, RichInlineText, RichRunKind};
use crate::span::{Span, Utf16Index};
use std::ops::Range;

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

/// Converts a core [RichText] into [RichInlineText] without splitting inline math.
pub(crate) fn rich_text_without_math(rich: RichText) -> RichInlineText {
    let runs = rich
        .runs
        .into_iter()
        .map(|run| RichInlineRun {
            kind: match run.kind {
                RunKind::Text => RichRunKind::Text,
                RunKind::Code => RichRunKind::Code,
                RunKind::SoftBreak => RichRunKind::SoftBreak,
                RunKind::HardBreak => RichRunKind::HardBreak,
                RunKind::Image => RichRunKind::Image,
            },
            style: run.style,
            link: run.link,
            image: run.image,
            math: None,
            display: run.display,
            source: run.source,
        })
        .collect();
    RichInlineText {
        text: rich.text,
        runs,
        links: rich.links,
        math_ranges: Vec::new(),
    }
}

/// Converts a core [RichText] into [RichInlineText], splitting currency-safe inline math
/// (`$...$`, `$$...$$`, `\(...\)`, `\[...\]`) into dedicated `InlineMath` / `DisplayMath` runs
/// and `math_ranges` in strictly O(N) time.
pub(crate) fn split_inline_math(rich: RichText, src: &str, utf16: &Utf16Index) -> RichInlineText {
    if rich.text.is_empty() {
        return rich_text_without_math(rich);
    }

    let mut out_runs = Vec::with_capacity(rich.runs.len());
    let mut math_ranges = Vec::new();

    for run in &rich.runs {
        if run.kind != RunKind::Text || run.link.is_some() || run.image.is_some() {
            out_runs.push(RichInlineRun {
                kind: match run.kind {
                    RunKind::Text => RichRunKind::Text,
                    RunKind::Code => RichRunKind::Code,
                    RunKind::SoftBreak => RichRunKind::SoftBreak,
                    RunKind::HardBreak => RichRunKind::HardBreak,
                    RunKind::Image => RichRunKind::Image,
                },
                style: run.style,
                link: run.link,
                image: run.image,
                math: None,
                display: run.display,
                source: run.source,
            });
            continue;
        }

        let start = run.display.byte_start as usize;
        let end = run.display.byte_end as usize;
        let Some(slice) = rich.text.get(start..end) else {
            continue;
        };
        let src_start = run.source.byte_start as usize;
        let src_end = run.source.byte_end as usize;
        let src_slice = src.get(src_start..src_end);
        let may_have_math = slice.contains('$')
            || slice.contains('\\')
            || src_slice.is_some_and(|s| s.contains("\\(") || s.contains("\\["));

        if !may_have_math {
            out_runs.push(RichInlineRun {
                kind: RichRunKind::Text,
                style: run.style,
                link: None,
                image: None,
                math: None,
                display: run.display,
                source: run.source,
            });
            continue;
        }

        let (matches, align) = scan_inline_math_matches(slice, src_slice);
        if matches.is_empty() {
            out_runs.push(RichInlineRun {
                kind: RichRunKind::Text,
                style: run.style,
                link: None,
                image: None,
                math: None,
                display: run.display,
                source: run.source,
            });
            continue;
        }

        let mut cursor = 0usize;
        let mut cursor_u16 = run.display.utf16_start;
        for m in matches {
            if m.disp_start > cursor {
                let seg = &slice[cursor..m.disp_start];
                let seg_u16 = utf16_len(seg);
                let disp = Span {
                    byte_start: run.display.byte_start + cursor as u64,
                    byte_end: run.display.byte_start + m.disp_start as u64,
                    utf16_start: cursor_u16,
                    utf16_end: cursor_u16 + seg_u16,
                };
                let src_span = match (m.src_start_rel, &align) {
                    (Some(sr), Some(a)) => {
                        let prev_src = a
                            .disp_to_src
                            .get(cursor)
                            .copied()
                            .unwrap_or(src_end - src_start);
                        let abs_s = (src_start + prev_src).min(src_end);
                        let abs_e = (src_start + sr).min(src_end).max(abs_s);
                        utf16.span(abs_s, abs_e)
                    }
                    _ => run.source,
                };
                out_runs.push(RichInlineRun {
                    kind: RichRunKind::Text,
                    style: run.style,
                    link: None,
                    image: None,
                    math: None,
                    display: disp,
                    source: src_span,
                });
                cursor_u16 += seg_u16;
            }

            let m_slice = &slice[m.disp_start..m.disp_end];
            let m_u16 = utf16_len(m_slice);
            let m_disp = Span {
                byte_start: run.display.byte_start + m.disp_start as u64,
                byte_end: run.display.byte_start + m.disp_end as u64,
                utf16_start: cursor_u16,
                utf16_end: cursor_u16 + m_u16,
            };
            let m_source = match (m.src_start_rel, m.src_end_rel) {
                (Some(ss), Some(se)) if src_start + se <= src.len() => {
                    utf16.span(src_start + ss, src_start + se)
                }
                _ => run.source,
            };
            let math_idx = math_ranges.len() as u32;
            math_ranges.push(MathRange {
                display_mode: m.display_mode,
                tex: m.tex,
                display: m_disp,
                source: m_source,
            });
            out_runs.push(RichInlineRun {
                kind: if m.display_mode {
                    RichRunKind::DisplayMath
                } else {
                    RichRunKind::InlineMath
                },
                style: run.style,
                link: None,
                image: None,
                math: Some(math_idx),
                display: m_disp,
                source: m_source,
            });
            cursor = m.disp_end;
            cursor_u16 += m_u16;
        }
        if cursor < slice.len() {
            let tail = &slice[cursor..];
            let tail_u16 = utf16_len(tail);
            let disp = Span {
                byte_start: run.display.byte_start + cursor as u64,
                byte_end: run.display.byte_end,
                utf16_start: cursor_u16,
                utf16_end: cursor_u16 + tail_u16,
            };
            let tail_src = if let Some(a) = &align {
                let s_rel = a
                    .disp_to_src
                    .get(cursor)
                    .copied()
                    .unwrap_or(src_end - src_start);
                let abs_s = (src_start + s_rel).min(src_end);
                utf16.span(abs_s, src_end.max(abs_s))
            } else {
                run.source
            };
            out_runs.push(RichInlineRun {
                kind: RichRunKind::Text,
                style: run.style,
                link: None,
                image: None,
                math: None,
                display: disp,
                source: tail_src,
            });
        }
    }

    RichInlineText {
        text: rich.text,
        runs: out_runs,
        links: rich.links,
        math_ranges,
    }
}

struct AlignmentMap {
    escaped: Vec<bool>,
    /// For every display byte offset `0..=slice.len()`, the aligned byte offset in `src`.
    disp_to_src: Vec<usize>,
}

/// Finds the end byte of a verbatim `$...$` or `$$...$$` span in `slice[from..]` matching
/// `inline::mod`'s `literal_math` rule, using pre-indexed single/double dollar offsets in O(1)
/// amortized time.
fn verbatim_dollar_span_end(
    slice: &str,
    from: usize,
    single_dollars: &[usize],
    double_dollars: &[usize],
    sd_cur: &mut usize,
    dd_cur: &mut usize,
) -> Option<usize> {
    let b = slice.as_bytes();
    if b.get(from) != Some(&b'$') {
        return None;
    }
    let width = b[from..].iter().take_while(|&&c| c == b'$').count();
    let inner_start = from + width;
    if width == 2 {
        while *dd_cur < double_dollars.len() && double_dollars[*dd_cur] < inner_start {
            *dd_cur += 1;
        }
        let close = *double_dollars.get(*dd_cur)?;
        Some(close + 2)
    } else if width == 1 && b.get(inner_start).is_some_and(|c| !c.is_ascii_whitespace()) {
        while *sd_cur < single_dollars.len() && single_dollars[*sd_cur] < inner_start {
            *sd_cur += 1;
        }
        let close = *single_dollars.get(*sd_cur)?;
        if is_currency_safe_inline_dollar(slice, inner_start, close) {
            Some(close + 1)
        } else {
            None
        }
    } else {
        None
    }
}

/// Skips blockquote markers (`> `) and stripped leading indentation in `src` right after a line
/// break whenever `src` holds container markers absent from the flattened display `slice`.
fn skip_line_continuation_prefix(sb: &[u8], si: &mut usize, db: &[u8], di: usize) {
    while *si < sb.len() && di < db.len() && sb[*si] != db[di] {
        let before = *si;
        while *si < sb.len() && matches!(sb[*si], b' ' | b'\t') {
            *si += 1;
        }
        if sb.get(*si) == Some(&b'>') {
            *si += 1;
            if sb.get(*si).is_some_and(|&c| c == b' ' || c == b'\t') {
                *si += 1;
            }
            continue;
        }
        if *si == before {
            break;
        }
    }
}

fn align_display_to_source(slice: &str, src: &str) -> AlignmentMap {
    let mut escaped = vec![false; slice.len()];
    let mut disp_to_src = vec![src.len(); slice.len() + 1];
    let sb = src.as_bytes();
    let db = slice.as_bytes();

    // Pre-index unescaped single/double dollar runs in `slice` so verbatim `literal_math` spans
    // (which keep `\\`, `\{`, `\,` unescaped in both `src` and `slice`) advance 1:1 without
    // consuming `\\` as a CommonMark backslash escape.
    let mut slice_single_dollars = Vec::new();
    let mut slice_double_dollars = Vec::new();
    {
        let mut k = 0;
        while k < db.len() {
            if db[k] == b'\\' {
                k += 2;
                continue;
            }
            if db[k] == b'$' {
                let s = k;
                while k < db.len() && db[k] == b'$' {
                    k += 1;
                }
                match k - s {
                    1 => slice_single_dollars.push(s),
                    2 => slice_double_dollars.push(s),
                    _ => {}
                }
            } else {
                k += 1;
            }
        }
    }
    let mut sd_cur = 0usize;
    let mut dd_cur = 0usize;
    let mut verbatim_disp_end = 0usize;

    let (mut si, mut di) = (0usize, 0usize);
    while si < sb.len() && di < db.len() {
        disp_to_src[di] = si;

        // Inside a verbatim `$...$` / `$$...$$` math span: advance 1:1 (only normalizing CRLF
        // and container line-continuation prefixes like `> `), NEVER treating `\\` as an escape.
        if di < verbatim_disp_end {
            if sb[si] == b'\r' && sb.get(si + 1) == Some(&b'\n') && db[di] == b'\n' {
                si += 2;
                di += 1;
                skip_line_continuation_prefix(sb, &mut si, db, di);
                continue;
            }
            if sb[si] == b'\n' && db[di] == b'\n' {
                si += 1;
                di += 1;
                skip_line_continuation_prefix(sb, &mut si, db, di);
                continue;
            }
            let Some(sc) = src.get(si..).and_then(|s| s.chars().next()) else {
                break;
            };
            let Some(dc) = slice.get(di..).and_then(|s| s.chars().next()) else {
                break;
            };
            for k in 0..dc.len_utf8() {
                disp_to_src[di + k] = si;
            }
            si += sc.len_utf8();
            di += dc.len_utf8();
            continue;
        }

        if sb[si] == b'$'
            && db[di] == b'$'
            && let Some(v_end) = verbatim_dollar_span_end(
                slice,
                di,
                &slice_single_dollars,
                &slice_double_dollars,
                &mut sd_cur,
                &mut dd_cur,
            )
        {
            verbatim_disp_end = v_end;
            si += 1;
            di += 1;
            continue;
        }

        if sb[si] == b'\\' && si + 1 < sb.len() && sb[si + 1].is_ascii_punctuation() {
            let target = sb[si + 1];
            if db[di] == target {
                if target != b'\\' {
                    escaped[di] = true;
                }
                si += 2;
                di += 1;
                continue;
            }
        }
        if sb[si] == b'\r' && sb.get(si + 1) == Some(&b'\n') && db[di] == b'\n' {
            si += 2;
            di += 1;
            skip_line_continuation_prefix(sb, &mut si, db, di);
            continue;
        }
        if sb[si] == b'\n' && db[di] == b'\n' {
            si += 1;
            di += 1;
            skip_line_continuation_prefix(sb, &mut si, db, di);
            continue;
        }
        if sb[si] == b'&'
            && let Some(src_tail) = src.get(si..)
            && let Some((decoded, src_len)) = decode_html_entity(src_tail)
            && slice.get(di..).is_some_and(|d| d.starts_with(&decoded))
        {
            for k in 0..decoded.len() {
                disp_to_src[di + k] = si;
            }
            si += src_len;
            di += decoded.len();
            continue;
        }
        let Some(sc) = src.get(si..).and_then(|s| s.chars().next()) else {
            break;
        };
        let Some(dc) = slice.get(di..).and_then(|s| s.chars().next()) else {
            break;
        };
        for k in 0..dc.len_utf8() {
            disp_to_src[di + k] = si;
        }
        si += sc.len_utf8();
        di += dc.len_utf8();
    }
    disp_to_src[di.min(slice.len())] = si.min(src.len());
    AlignmentMap {
        escaped,
        disp_to_src,
    }
}

struct InlineMathMatch {
    display_mode: bool,
    tex: String,
    disp_start: usize,
    disp_end: usize,
    src_start_rel: Option<usize>,
    src_end_rel: Option<usize>,
}

struct DelimIdx {
    single_dollars: Vec<usize>,
    double_dollars: Vec<usize>,
    close_parens: Vec<(usize, usize)>,
    close_brackets: Vec<(usize, usize)>,
    newlines: Vec<usize>,
}

impl DelimIdx {
    fn build(bytes: &[u8], escaped: &[bool]) -> Self {
        let len = bytes.len();
        let mut idx = Self {
            single_dollars: Vec::new(),
            double_dollars: Vec::new(),
            close_parens: Vec::new(),
            close_brackets: Vec::new(),
            newlines: Vec::new(),
        };
        let mut i = 0;
        while i < len {
            let b = bytes[i];
            if b == b'\n' || b == b'\r' {
                idx.newlines.push(i);
                i += 1;
                continue;
            }
            if b == b'\\' && i + 1 < len {
                match bytes[i + 1] {
                    b')' => idx.close_parens.push((i, i + 2)),
                    b']' => idx.close_brackets.push((i, i + 2)),
                    _ => {}
                }
                i += 2;
                continue;
            }
            if escaped[i] {
                match b {
                    b')' => idx.close_parens.push((i, i + 1)),
                    b']' => idx.close_brackets.push((i, i + 1)),
                    _ => {}
                }
                i += 1;
                continue;
            }
            if b == b'$' {
                let mut run_end = i;
                while run_end < len && bytes[run_end] == b'$' && !escaped[run_end] {
                    run_end += 1;
                }
                match run_end - i {
                    1 => idx.single_dollars.push(i),
                    2 => idx.double_dollars.push(i),
                    _ => {}
                }
                i = run_end;
                continue;
            }
            i += 1;
        }
        idx
    }
}

fn scan_inline_math_matches(
    slice: &str,
    src_slice: Option<&str>,
) -> (Vec<InlineMathMatch>, Option<AlignmentMap>) {
    let align = src_slice.map(|s| align_display_to_source(slice, s));
    let default_escaped;
    let escaped = match &align {
        Some(a) => a.escaped.as_slice(),
        None => {
            default_escaped = vec![false; slice.len()];
            default_escaped.as_slice()
        }
    };
    let bytes = slice.as_bytes();
    let len = bytes.len();
    let idx = DelimIdx::build(bytes, escaped);

    let mut out = Vec::new();
    let mut i = 0usize;
    let mut sd_cur = 0usize;
    let mut dd_cur = 0usize;
    let mut cp_cur = 0usize;
    let mut cb_cur = 0usize;
    let mut nl_cur = 0usize;

    let src_range = |ds: usize, de: usize| -> (Option<usize>, Option<usize>) {
        match &align {
            Some(a) => (
                a.disp_to_src.get(ds).copied(),
                a.disp_to_src.get(de).copied(),
            ),
            None => (None, None),
        }
    };

    while i < len {
        // 1. `\[...\]`
        let open_bracket = if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1] == b'[' {
            Some(i + 2)
        } else if bytes[i] == b'[' && escaped[i] {
            Some(i + 1)
        } else {
            None
        };
        if let Some(inner_start) = open_bracket {
            while cb_cur < idx.close_brackets.len() && idx.close_brackets[cb_cur].0 < inner_start {
                cb_cur += 1;
            }
            if let Some(&(close_start, close_end)) = idx.close_brackets.get(cb_cur) {
                let (ss, se) = src_range(i, close_end);
                let raw_tex = extract_delimited_source_tex(src_slice, ss, se, b"\\[", b"\\]")
                    .unwrap_or(&slice[inner_start..close_start]);
                let trimmed = raw_tex.trim();
                if !trimmed.is_empty() {
                    out.push(InlineMathMatch {
                        display_mode: true,
                        tex: trimmed.to_string(),
                        disp_start: i,
                        disp_end: close_end,
                        src_start_rel: ss,
                        src_end_rel: se,
                    });
                    i = close_end;
                    continue;
                }
            }
        }

        // 2. `\(...\)`
        let open_paren = if bytes[i] == b'\\' && i + 1 < len && bytes[i + 1] == b'(' {
            Some(i + 2)
        } else if bytes[i] == b'(' && escaped[i] {
            Some(i + 1)
        } else {
            None
        };
        if let Some(inner_start) = open_paren {
            while cp_cur < idx.close_parens.len() && idx.close_parens[cp_cur].0 < inner_start {
                cp_cur += 1;
            }
            if let Some(&(close_start, close_end)) = idx.close_parens.get(cp_cur) {
                let (ss, se) = src_range(i, close_end);
                let raw_tex = extract_delimited_source_tex(src_slice, ss, se, b"\\(", b"\\)")
                    .unwrap_or(&slice[inner_start..close_start]);
                let trimmed = raw_tex.trim();
                if !trimmed.is_empty() {
                    out.push(InlineMathMatch {
                        display_mode: false,
                        tex: trimmed.to_string(),
                        disp_start: i,
                        disp_end: close_end,
                        src_start_rel: ss,
                        src_end_rel: se,
                    });
                    i = close_end;
                    continue;
                }
            }
        }

        // 3. Unescaped `$` and `$$`
        if bytes[i] == b'$' && !escaped[i] {
            let mut run_end = i;
            while run_end < len && bytes[run_end] == b'$' && !escaped[run_end] {
                run_end += 1;
            }
            let run_len = run_end - i;
            if run_len == 2 {
                while dd_cur < idx.double_dollars.len() && idx.double_dollars[dd_cur] < run_end {
                    dd_cur += 1;
                }
                if let Some(&close_start) = idx.double_dollars.get(dd_cur) {
                    let close_end = close_start + 2;
                    let (ss, se) = src_range(i, close_end);
                    let raw_tex = extract_delimited_source_tex(src_slice, ss, se, b"$$", b"$$")
                        .unwrap_or(&slice[run_end..close_start]);
                    let trimmed = raw_tex.trim();
                    if !trimmed.is_empty() {
                        out.push(InlineMathMatch {
                            display_mode: true,
                            tex: trimmed.to_string(),
                            disp_start: i,
                            disp_end: close_end,
                            src_start_rel: ss,
                            src_end_rel: se,
                        });
                        i = close_end;
                        continue;
                    }
                }
            } else if run_len == 1 && bytes.get(i + 1).is_some_and(|b| !b.is_ascii_whitespace()) {
                while nl_cur < idx.newlines.len() && idx.newlines[nl_cur] <= i {
                    nl_cur += 1;
                }
                let line_end = idx.newlines.get(nl_cur).copied().unwrap_or(len);
                while sd_cur < idx.single_dollars.len() && idx.single_dollars[sd_cur] <= i {
                    sd_cur += 1;
                }
                if let Some(&close_start) = idx.single_dollars.get(sd_cur)
                    && close_start > i + 1
                    && close_start < line_end
                    && is_currency_safe_inline_dollar(slice, i + 1, close_start)
                {
                    let close_end = close_start + 1;
                    let (ss, se) = src_range(i, close_end);
                    let raw_tex = extract_delimited_source_tex(src_slice, ss, se, b"$", b"$")
                        .unwrap_or(&slice[i + 1..close_start]);
                    out.push(InlineMathMatch {
                        display_mode: false,
                        tex: raw_tex.to_string(),
                        disp_start: i,
                        disp_end: close_end,
                        src_start_rel: ss,
                        src_end_rel: se,
                    });
                    i = close_end;
                    continue;
                }
            }
            i = run_end;
            continue;
        }

        if let Some(ch) = slice[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    (out, align)
}

fn extract_delimited_source_tex<'a>(
    src_slice: Option<&'a str>,
    ss: Option<usize>,
    se: Option<usize>,
    open: &[u8],
    close: &[u8],
) -> Option<&'a str> {
    let s = src_slice?.get(ss?..se?)?;
    let sb = s.as_bytes();
    if sb.len() >= open.len() + close.len() && sb.starts_with(open) && sb.ends_with(close) {
        s.get(open.len()..sb.len() - close.len())
    } else {
        None
    }
}

fn utf16_len(s: &str) -> u64 {
    s.encode_utf16().count() as u64
}
