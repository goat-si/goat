//! Linear-time O(N) LaTeX math range extraction over flattened `RichText` display runs.
//!
//! Scans only plain text runs (`RunKind::Text`) outside links and images. Uses pre-indexed
//! delimiter position tables with monotonic cursors so worst-case runtime is strictly O(N) even
//! on adversarial inputs full of unmatched `$1 $1 $1 ...` currency tokens.
//!
//! When the original Markdown source is available, preserves source backslash-escape information
//! so escaped dollars (`\$x\$`) are never misclassified as math and ordinary single-backslash
//! LaTeX delimiters (`\(x\)`, `\[x\]`) are recognized alongside `$...$` and `$$...$$`.

use goat2_client_markdown::{RichText, RunKind};

use super::types::{FfiMarkdownMathRange, FfiMarkdownSpan};

/// Extracts inline (`$...$`, `\(...\)`) and display (`$$...$$`, `\[...\]`) LaTeX math ranges in
/// strictly O(N) time, returning flat display spans in ascending offset order.
pub(crate) fn extract_math_ranges(
    rich: &RichText,
    source: Option<&str>,
) -> Vec<FfiMarkdownMathRange> {
    if rich.text.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    for run in &rich.runs {
        if run.kind != RunKind::Text || run.link.is_some() || run.image.is_some() {
            continue;
        }
        let start = run.display.byte_start as usize;
        let end = run.display.byte_end as usize;
        let Some(slice) = rich.text.get(start..end) else {
            continue;
        };
        let src_slice = source.and_then(|s| {
            let ss = run.source.byte_start as usize;
            let se = run.source.byte_end as usize;
            s.get(ss..se)
        });
        let may_have_math = slice.contains('$')
            || slice.contains('\\')
            || src_slice.is_some_and(|src| src.contains("\\(") || src.contains("\\["));
        if !may_have_math {
            continue;
        }
        scan_text_slice(
            slice,
            src_slice,
            run.display.byte_start,
            run.display.utf16_start,
            &mut out,
        );
    }
    out
}

/// Per-byte escape annotation aligned to `slice` (true when byte `i` was preceded by an unescaped
/// `\` in the original Markdown source, e.g. `\$`, `\(`, `\)`, `\[`, `\]`).
fn compute_escaped_mask(slice: &str, src_slice: Option<&str>) -> Vec<bool> {
    let mut escaped = vec![false; slice.len()];
    let Some(src) = src_slice else {
        return escaped;
    };
    if !src.contains('\\') {
        return escaped;
    }

    // Walk `src` and `slice` in lockstep (O(N)) to map CommonMark `\punct` escapes back to
    // display byte positions without losing alignment on non-escaped text.
    let sb = src.as_bytes();
    let db = slice.as_bytes();
    let (mut si, mut di) = (0usize, 0usize);
    while si < sb.len() && di < db.len() {
        if sb[si] == b'\\' && si + 1 < sb.len() && sb[si + 1].is_ascii_punctuation() {
            let target = sb[si + 1];
            if db[di] == target {
                escaped[di] = true;
                si += 2;
                di += 1;
                continue;
            }
            // Literal `\\` followed by `(` or `[` inside source: CommonMark unescaped `\\` -> `\`,
            // leaving the next display byte as `\`.
            if target == b'\\' && db[di] == b'\\' {
                si += 2;
                di += 1;
                continue;
            }
        }
        if sb[si] == db[di] {
            si += 1;
            di += 1;
        } else {
            // Entity or soft-wrap difference: advance cautiously without desyncing panics.
            di += 1;
            si += 1;
        }
    }
    escaped
}

struct DelimiterIndex {
    /// Positions of unescaped exact-1 `$` runs.
    single_dollars: Vec<usize>,
    /// Positions of unescaped exact-2 `$$` runs.
    double_dollars: Vec<usize>,
    /// `(start_in_display, end_in_display)` of closing `\)` (either literal `\)` or source-escaped `)`).
    close_parens: Vec<(usize, usize)>,
    /// `(start_in_display, end_in_display)` of closing `\]` (either literal `\]` or source-escaped `]`).
    close_brackets: Vec<(usize, usize)>,
    /// Positions of `\n` or `\r`.
    newlines: Vec<usize>,
}

impl DelimiterIndex {
    fn build(slice: &str, escaped: &[bool]) -> Self {
        let bytes = slice.as_bytes();
        let len = bytes.len();
        let mut idx = Self {
            single_dollars: Vec::new(),
            double_dollars: Vec::new(),
            close_parens: Vec::new(),
            close_brackets: Vec::new(),
            newlines: Vec::new(),
        };

        let mut i = 0usize;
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
                let run_len = run_end - i;
                if run_len == 1 {
                    idx.single_dollars.push(i);
                } else if run_len == 2 {
                    idx.double_dollars.push(i);
                }
                i = run_end;
                continue;
            }
            i += 1;
        }
        idx
    }
}

fn scan_text_slice(
    slice: &str,
    src_slice: Option<&str>,
    base_byte: u64,
    base_utf16: u64,
    out: &mut Vec<FfiMarkdownMathRange>,
) {
    let escaped = compute_escaped_mask(slice, src_slice);
    let idx = DelimiterIndex::build(slice, &escaped);
    let bytes = slice.as_bytes();
    let len = bytes.len();

    let mut i = 0usize;
    let mut u16_at_i = base_utf16;
    let mut sd_cur = 0usize;
    let mut dd_cur = 0usize;
    let mut cp_cur = 0usize;
    let mut cb_cur = 0usize;
    let mut nl_cur = 0usize;

    while i < len {
        // 1. Check `\[...\]` or source-escaped `[` ... `]` (display math).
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
                let inner = &slice[inner_start..close_start];
                if !inner.trim().is_empty() {
                    let span_u16 = utf16_len(&slice[i..close_end]);
                    out.push(FfiMarkdownMathRange {
                        display_mode: true,
                        tex: inner.trim().to_owned(),
                        display: FfiMarkdownSpan {
                            byte_start: base_byte + i as u64,
                            byte_end: base_byte + close_end as u64,
                            utf16_start: u16_at_i,
                            utf16_end: u16_at_i + span_u16,
                        },
                    });
                    u16_at_i += span_u16;
                    i = close_end;
                    continue;
                }
            }
        }

        // 2. Check `\(...\)` or source-escaped `(` ... `)` (inline math).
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
                let inner = &slice[inner_start..close_start];
                if !inner.trim().is_empty() {
                    let span_u16 = utf16_len(&slice[i..close_end]);
                    out.push(FfiMarkdownMathRange {
                        display_mode: false,
                        tex: inner.trim().to_owned(),
                        display: FfiMarkdownSpan {
                            byte_start: base_byte + i as u64,
                            byte_end: base_byte + close_end as u64,
                            utf16_start: u16_at_i,
                            utf16_end: u16_at_i + span_u16,
                        },
                    });
                    u16_at_i += span_u16;
                    i = close_end;
                    continue;
                }
            }
        }

        // 3. Check unescaped `$` and `$$` runs in strictly amortized O(1) per delimiter.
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
                    let inner = &slice[run_end..close_start];
                    if !inner.trim().is_empty() {
                        let close_end = close_start + 2;
                        let span_u16 = utf16_len(&slice[i..close_end]);
                        out.push(FfiMarkdownMathRange {
                            display_mode: true,
                            tex: inner.trim().to_owned(),
                            display: FfiMarkdownSpan {
                                byte_start: base_byte + i as u64,
                                byte_end: base_byte + close_end as u64,
                                utf16_start: u16_at_i,
                                utf16_end: u16_at_i + span_u16,
                            },
                        });
                        u16_at_i += span_u16;
                        i = close_end;
                        continue;
                    }
                }
            } else if run_len == 1 && bytes.get(i + 1).is_some_and(|b| !b.is_ascii_whitespace()) {
                while nl_cur < idx.newlines.len() && idx.newlines[nl_cur] <= i {
                    nl_cur += 1;
                }
                let line_end = idx.newlines.get(nl_cur).copied().unwrap_or(len);

                // Advance monotonic cursor to first valid closer strictly after `i + 1`.
                while sd_cur < idx.single_dollars.len()
                    && (idx.single_dollars[sd_cur] <= i + 1
                        || bytes[idx.single_dollars[sd_cur] - 1].is_ascii_whitespace())
                {
                    sd_cur += 1;
                }
                if let Some(&close_start) = idx.single_dollars.get(sd_cur)
                    && close_start < line_end
                {
                    let inner = &slice[i + 1..close_start];
                    if is_plausible_inline_tex(inner, bytes.get(close_start + 1).copied()) {
                        let close_end = close_start + 1;
                        let span_u16 = utf16_len(&slice[i..close_end]);
                        out.push(FfiMarkdownMathRange {
                            display_mode: false,
                            tex: inner.to_owned(),
                            display: FfiMarkdownSpan {
                                byte_start: base_byte + i as u64,
                                byte_end: base_byte + close_end as u64,
                                utf16_start: u16_at_i,
                                utf16_end: u16_at_i + span_u16,
                            },
                        });
                        u16_at_i += span_u16;
                        i = close_end;
                        continue;
                    }
                }
            }

            u16_at_i += run_len as u64;
            i = run_end;
            continue;
        }

        // Advance one UTF-8 scalar value (linear progress).
        if let Some(ch) = slice[i..].chars().next() {
            i += ch.len_utf8();
            u16_at_i += ch.len_utf16() as u64;
        } else {
            break;
        }
    }
}

fn utf16_len(s: &str) -> u64 {
    s.encode_utf16().count() as u64
}

/// Guards against pairing ordinary currency expressions such as `$5 and $10`.
fn is_plausible_inline_tex(inner: &str, next_byte: Option<u8>) -> bool {
    if inner.is_empty() {
        return false;
    }
    if next_byte.is_some_and(|b| b.is_ascii_digit()) {
        return false;
    }
    let bytes = inner.as_bytes();
    if bytes[0].is_ascii_digit() {
        let after_digits = bytes
            .iter()
            .position(|b| !b.is_ascii_digit() && *b != b'.' && *b != b',')
            .unwrap_or(bytes.len());
        if after_digits < bytes.len()
            && bytes[after_digits].is_ascii_whitespace()
            && !inner.contains(['\\', '^', '_', '=', '+', '-', '*', '/', '<', '>', '{', '}'])
        {
            return false;
        }
    }
    true
}
