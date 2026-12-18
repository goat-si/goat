//! Strictly linear O(N) LaTeX math range extraction over flattened `RichText` display runs.
//!
//! Scans only plain text runs (`RunKind::Text`) outside links and images. Uses pre-indexed
//! delimiter tables, O(1) prefix counts for mathematical operators, and monotonic cursors so
//! worst-case runtime is strictly O(N) even on adversarial inputs such as `"$1 ".repeat(n) + "x$"`.
//!
//! When the original Markdown source is available, performs entity-aware alignment to preserve
//! backslash-escape provenance so escaped dollars (`\$x\$`, `&amp; \$x\$`) are never misclassified
//! as math while ordinary single-backslash LaTeX delimiters (`\(x\)`, `\[x\]`) are recognized.

use goat2_client_markdown::{RichText, RunKind};

use super::types::{FfiMarkdownMathRange, FfiMarkdownSpan};

/// Extracts inline (`$...$`, `\(...\)`) and display (`$$...$$`, `\[...\]`) LaTeX math ranges in
/// strictly O(N) time, returning flat display spans in ascending offset order.
pub(crate) fn extract_math_ranges(
    rich: &RichText,
    source: Option<&str>,
) -> Vec<FfiMarkdownMathRange> {
    extract_math_ranges_counted(rich, source).0
}

/// Internal entry point also returning deterministic scanner work units for O(N) scaling proofs.
pub(crate) fn extract_math_ranges_counted(
    rich: &RichText,
    source: Option<&str>,
) -> (Vec<FfiMarkdownMathRange>, u64) {
    if rich.text.is_empty() {
        return (Vec::new(), 0);
    }

    let mut out = Vec::new();
    let mut ops = 0u64;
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
        ops += scan_text_slice(
            slice,
            src_slice,
            run.display.byte_start,
            run.display.utf16_start,
            &mut out,
        );
    }
    (out, ops)
}

/// Checks if `src[si..]` begins with a CommonMark HTML entity (`&name;`, `&#123;`, `&#x1f;`) that
/// was decoded into fewer bytes in `slice[di..]`, returning `(src_len, display_len)`.
fn match_decoded_entity(src: &str, si: usize, slice: &str, di: usize) -> Option<(usize, usize)> {
    let sb = src.as_bytes();
    if sb.get(si) != Some(&b'&') {
        return None;
    }
    let tail = &sb[si + 1..];
    let limit = tail.len().min(33);
    let semi_rel = tail[..limit].iter().position(|&b| b == b';')?;
    if semi_rel == 0 {
        return None;
    }
    let body = &tail[..semi_rel];
    let valid_entity = if body[0] == b'#' {
        if body.len() >= 3 && matches!(body[1], b'x' | b'X') {
            body[2..].iter().all(u8::is_ascii_hexdigit)
        } else {
            body.len() >= 2 && body[1..].iter().all(u8::is_ascii_digit)
        }
    } else {
        body.iter().all(u8::is_ascii_alphanumeric)
    };
    if !valid_entity {
        return None;
    }
    let entity_src_len = semi_rel + 2;
    let src_after = si + entity_src_len;
    // An HTML5 entity decodes to 1 or 2 Unicode scalar values in `slice[di..]`.
    let disp_tail = slice.get(di..)?;
    let mut chars = disp_tail.char_indices();
    let mut candidate_ends = [0usize; 2];
    let mut count = 0usize;
    for (_, ch) in chars.by_ref().take(2) {
        let prev = if count == 0 {
            0
        } else {
            candidate_ends[count - 1]
        };
        candidate_ends[count] = prev + ch.len_utf8();
        count += 1;
    }
    if count == 0 {
        return None;
    }
    // Compare the suffix after the entity in `src` against both the decoded offset and the
    // literal (undecoded) offset so `&amp;amp;` is recognized as decoded `&` + literal `amp;`
    // while unknown `&notanentity;` stays literal.
    let expected_next = match sb.get(src_after) {
        Some(&b'\\') if sb.get(src_after + 1).is_some_and(u8::is_ascii_punctuation) => {
            sb.get(src_after + 1).map(|&b| b as char)
        }
        _ => src.get(src_after..).and_then(|s| s.chars().next()),
    };
    let literal_prefix_matches = slice.get(di..di + entity_src_len) == src.get(si..src_after);
    let literal_suffix_matches = literal_prefix_matches
        && slice
            .get(di + entity_src_len..)
            .and_then(|s| s.chars().next())
            == expected_next;
    for &disp_len in &candidate_ends[..count] {
        let next_disp = slice.get(di + disp_len..).and_then(|s| s.chars().next());
        if next_disp == expected_next {
            // If literal prefix & suffix match too (e.g. `&notanentity;x` where `x` is identical),
            // check one more character of context before preferring decoded over literal.
            if literal_suffix_matches
                && !matches!(&sb[si..src_after], b"&amp;" | b"&lt;" | b"&gt;" | b"&quot;")
            {
                return None;
            }
            return Some((entity_src_len, disp_len));
        }
    }
    if literal_prefix_matches {
        return None;
    }
    Some((entity_src_len, candidate_ends[0]))
}

/// Per-byte escape annotation aligned to `slice` (true when byte `i` was preceded by an unescaped
/// `\` in the original Markdown source, e.g. `\$`, `\(`, `\)`, `\[`, `\]`), preserving alignment
/// across HTML entities (`&amp;`, `&#38;`, `&copy;`) and multi-byte Unicode scalars in O(N) time.
fn compute_escaped_mask(slice: &str, src_slice: Option<&str>) -> Vec<bool> {
    let mut escaped = vec![false; slice.len()];
    let Some(src) = src_slice else {
        return escaped;
    };
    if !src.contains('\\') {
        return escaped;
    }

    let sb = src.as_bytes();
    let db = slice.as_bytes();
    let (mut si, mut di) = (0usize, 0usize);
    while si < sb.len() && di < db.len() {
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
        if sb[si] == b'&'
            && let Some((src_len, disp_len)) = match_decoded_entity(src, si, slice, di)
        {
            si += src_len;
            di += disp_len;
            continue;
        }
        // Always advance by full UTF-8 scalar values so `si` and `di` remain on char boundaries
        // even when distinct multi-byte Unicode characters share leading bytes.
        let Some(sc) = src.get(si..).and_then(|s| s.chars().next()) else {
            break;
        };
        let Some(dc) = slice.get(di..).and_then(|s| s.chars().next()) else {
            break;
        };
        si += sc.len_utf8();
        di += dc.len_utf8();
    }
    escaped
}

fn is_math_operator_byte(b: u8) -> bool {
    matches!(
        b,
        b'\\' | b'^' | b'_' | b'=' | b'+' | b'-' | b'*' | b'/' | b'<' | b'>' | b'{' | b'}'
    )
}

fn is_currency_number_byte(b: u8) -> bool {
    b.is_ascii_digit() || b == b'.' || b == b','
}

struct DelimiterIndex {
    single_dollars: Vec<usize>,
    double_dollars: Vec<usize>,
    close_parens: Vec<(usize, usize)>,
    close_brackets: Vec<(usize, usize)>,
    newlines: Vec<usize>,
    /// Prefix sum of mathematical operator bytes in `slice[..k]` for O(1) range checks.
    math_op_prefix: Vec<u32>,
    /// For each byte offset `k`, the first index `>= k` whose byte is NOT a currency number char.
    next_non_num: Vec<usize>,
}

impl DelimiterIndex {
    fn build(slice: &str, escaped: &[bool]) -> (Self, u64) {
        let bytes = slice.as_bytes();
        let len = bytes.len();
        let mut idx = Self {
            single_dollars: Vec::new(),
            double_dollars: Vec::new(),
            close_parens: Vec::new(),
            close_brackets: Vec::new(),
            newlines: Vec::new(),
            math_op_prefix: vec![0; len + 1],
            next_non_num: vec![len; len + 1],
        };

        let mut ops = 0u64;
        for (k, &b) in bytes.iter().enumerate() {
            idx.math_op_prefix[k + 1] = idx.math_op_prefix[k] + u32::from(is_math_operator_byte(b));
            ops += 1;
        }
        let mut next_non = len;
        for (k, &b) in bytes.iter().enumerate().rev() {
            if !is_currency_number_byte(b) {
                next_non = k;
            }
            idx.next_non_num[k] = next_non;
            ops += 1;
        }

        let mut i = 0usize;
        while i < len {
            ops += 1;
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
        (idx, ops)
    }

    /// O(1) plausibility check preventing `$5 and $10` currency false positives without scanning
    /// candidate substrings.
    fn is_plausible_inline_tex(&self, bytes: &[u8], inner_start: usize, inner_end: usize) -> bool {
        if inner_start >= inner_end {
            return false;
        }
        if bytes.get(inner_end + 1).is_some_and(u8::is_ascii_digit) {
            return false;
        }
        if bytes[inner_start].is_ascii_digit() {
            let after_num = self.next_non_num[inner_start].min(inner_end);
            let has_math_op = self.math_op_prefix[inner_end] > self.math_op_prefix[inner_start];
            if after_num < inner_end && bytes[after_num].is_ascii_whitespace() && !has_math_op {
                return false;
            }
        }
        true
    }
}

fn scan_text_slice(
    slice: &str,
    src_slice: Option<&str>,
    base_byte: u64,
    base_utf16: u64,
    out: &mut Vec<FfiMarkdownMathRange>,
) -> u64 {
    let escaped = compute_escaped_mask(slice, src_slice);
    let (idx, mut ops) = DelimiterIndex::build(slice, &escaped);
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
        ops += 1;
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
                ops += 1;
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
                ops += 1;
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

        // 3. Check unescaped `$` and `$$` runs in strictly O(1) amortized time.
        if bytes[i] == b'$' && !escaped[i] {
            let mut run_end = i;
            while run_end < len && bytes[run_end] == b'$' && !escaped[run_end] {
                run_end += 1;
            }
            let run_len = run_end - i;

            if run_len == 2 {
                while dd_cur < idx.double_dollars.len() && idx.double_dollars[dd_cur] < run_end {
                    dd_cur += 1;
                    ops += 1;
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
                    ops += 1;
                }
                let line_end = idx.newlines.get(nl_cur).copied().unwrap_or(len);

                // Inline `$...$` cannot span across another unescaped `$`: inspect only the
                // immediately following single `$` on the same line so currency like `$5 and $10`
                // can never absorb a subsequent formula such as `$x+y$`.
                while sd_cur < idx.single_dollars.len() && idx.single_dollars[sd_cur] <= i {
                    sd_cur += 1;
                    ops += 1;
                }
                if let Some(&close_start) = idx.single_dollars.get(sd_cur)
                    && close_start > i + 1
                    && close_start < line_end
                    && !bytes[close_start - 1].is_ascii_whitespace()
                    && idx.is_plausible_inline_tex(bytes, i + 1, close_start)
                {
                    let close_end = close_start + 1;
                    let span_u16 = utf16_len(&slice[i..close_end]);
                    out.push(FfiMarkdownMathRange {
                        display_mode: false,
                        tex: slice[i + 1..close_start].to_owned(),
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

            u16_at_i += run_len as u64;
            i = run_end;
            continue;
        }

        if let Some(ch) = slice[i..].chars().next() {
            i += ch.len_utf8();
            u16_at_i += ch.len_utf16() as u64;
        } else {
            break;
        }
    }
    ops
}

fn utf16_len(s: &str) -> u64 {
    s.encode_utf16().count() as u64
}
