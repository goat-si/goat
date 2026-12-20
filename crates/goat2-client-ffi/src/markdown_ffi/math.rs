//! Strictly linear O(N) LaTeX math range extraction over flattened `RichText` display runs.
//!
//! Scans only plain text runs (`RunKind::Text`) outside links and images. Uses pre-indexed
//! delimiter tables, O(1) prefix counts for mathematical operators, and monotonic cursors so
//! worst-case runtime is strictly O(N) even on adversarial inputs such as `"$1 ".repeat(n) + "x$"`.
//!
//! When the original Markdown source is available, performs entity-aware alignment to preserve
//! backslash-escape provenance so escaped dollars (`\$x\$`, `&amp; \$x\$`) are never misclassified
//! as math while ordinary single-backslash LaTeX delimiters (`\(x\)`, `\[x\]`) are recognized.

use goat2_client_markdown::{RichText, RunKind, decode_html_entity};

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

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x11FF
            | 0x2E80..=0x2FDF
            | 0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x3100..=0x318F
            | 0x31A0..=0x31FF
            | 0x3200..=0x9FFF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7FF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x3FFFF
    )
}

fn is_currency_safe_verbatim_single_dollar(slice: &str, inner_start: usize, close: usize) -> bool {
    let b = slice.as_bytes();
    if inner_start >= close
        || b[inner_start].is_ascii_whitespace()
        || b[close - 1].is_ascii_whitespace()
        || b[inner_start..close].contains(&b'\n')
    {
        return false;
    }
    if b.get(close + 1)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return false;
    }
    if matches!(b[close - 1], b'(' | b'[') {
        return false;
    }
    if b[inner_start].is_ascii_digit() {
        if matches!(b[close - 1], b'-' | b'+' | b'/' | b',' | b';' | b':' | b'~') {
            return false;
        }
        let inner = &slice[inner_start..close];
        if inner.ends_with('\u{2013}') || inner.ends_with('\u{2014}') {
            return false;
        }
        let mut after_num = inner_start;
        while after_num < close && is_currency_number_byte(b[after_num]) {
            after_num += 1;
        }
        if after_num < close {
            let has_backslash = b[inner_start..close].contains(&b'\\');
            if !has_backslash && inner.chars().any(is_cjk_char) {
                return false;
            }
            if b[after_num].is_ascii_whitespace()
                && !b[inner_start..close]
                    .iter()
                    .any(|&c| is_math_operator_byte(c))
            {
                return false;
            }
        }
    }
    true
}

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

/// Per-byte escape annotation aligned to `slice` (true when byte `i` was preceded by an unescaped
/// `\` in the original Markdown source, e.g. `\$`, `\(`, `\)`, `\[`, `\]`), preserving exact
/// lockstep alignment across verbatim `$...$`/`$$...$$` LaTeX `\\` spans, HTML entities
/// (`&amp;`, `&copy;&copy;&amp;`, `&#38;`, `&#x26;`), CRLF/blockquote continuation normalization,
/// and multi-byte Unicode scalars in O(N) time.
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

    // Pre-index single/double dollar runs in `slice` to advance verbatim `literal_math` spans 1:1
    // without misaligning on unescaped LaTeX `\\`.
    let mut single_dollars = Vec::new();
    let mut double_dollars = Vec::new();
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
                    1 => single_dollars.push(s),
                    2 => double_dollars.push(s),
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
            si += sc.len_utf8();
            di += dc.len_utf8();
            continue;
        }

        if sb[si] == b'$' && db[di] == b'$' {
            let width = db[di..].iter().take_while(|&&c| c == b'$').count();
            let inner_start = di + width;
            let matched_end = if width == 2 {
                while dd_cur < double_dollars.len() && double_dollars[dd_cur] < inner_start {
                    dd_cur += 1;
                }
                double_dollars.get(dd_cur).map(|&c| c + 2)
            } else if width == 1
                && db
                    .get(inner_start)
                    .is_some_and(|c| !c.is_ascii_whitespace())
            {
                while sd_cur < single_dollars.len() && single_dollars[sd_cur] < inner_start {
                    sd_cur += 1;
                }
                single_dollars.get(sd_cur).and_then(|&c| {
                    if is_currency_safe_verbatim_single_dollar(slice, inner_start, c) {
                        Some(c + 1)
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            if let Some(v_end) = matched_end {
                verbatim_disp_end = v_end;
                si += 1;
                di += 1;
                continue;
            }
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
            si += src_len;
            di += decoded.len();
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
    /// Prefix sum of backslash bytes in `slice[..k]` for O(1) range checks.
    backslash_prefix: Vec<u32>,
    /// Prefix sum of CJK scalar leading bytes in `slice[..k]` for O(1) CJK-currency guard
    /// (preserves non-ASCII math symbols like `$2π$`, `$2×3$`, `$10°$`).
    cjk_prefix: Vec<u32>,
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
            backslash_prefix: vec![0; len + 1],
            cjk_prefix: vec![0; len + 1],
            next_non_num: vec![len; len + 1],
        };

        let mut ops = 0u64;
        for (k, &b) in bytes.iter().enumerate() {
            idx.math_op_prefix[k + 1] = idx.math_op_prefix[k] + u32::from(is_math_operator_byte(b));
            idx.backslash_prefix[k + 1] = idx.backslash_prefix[k] + u32::from(b == b'\\');
            ops += 1;
        }
        let mut cjk_acc = 0u32;
        for (k, ch) in slice.char_indices() {
            if is_cjk_char(ch) {
                cjk_acc += 1;
            }
            for byte_pos in k..k + ch.len_utf8() {
                idx.cjk_prefix[byte_pos + 1] = cjk_acc;
            }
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

    /// O(1) plausibility check preventing `$5 and $10`, `$100-$200`, `$10/$20`, `$100-$200($x$)`,
    /// `$100은($x$)`, `$10/$mo`, and `$100-$USD` currency false positives without scanning
    /// candidate substrings.
    fn is_plausible_inline_tex(
        &self,
        slice: &str,
        bytes: &[u8],
        inner_start: usize,
        inner_end: usize,
    ) -> bool {
        if inner_start >= inner_end {
            return false;
        }
        // Closing single `$` is never immediately followed by ASCII alphanumeric or `_`
        // (rejects `$100-$200`, `$10/$20`, `$10/$mo`, `$100-$USD`; allows `$x$입니다`, `$x$,`).
        if bytes
            .get(inner_end + 1)
            .is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return false;
        }
        // Reject dangling opening bracket/paren immediately before closing `$` (`$200($` before `$x$`).
        if matches!(bytes[inner_end - 1], b'(' | b'[') {
            return false;
        }
        if bytes[inner_start].is_ascii_digit() {
            // Reject dangling currency connectors (`$100-$`, `$10/$`, `$100,$`, `$100–$`).
            if matches!(
                bytes[inner_end - 1],
                b'-' | b'+' | b'/' | b',' | b';' | b':' | b'~'
            ) {
                return false;
            }
            let inner = &slice[inner_start..inner_end];
            if inner.ends_with('\u{2013}') || inner.ends_with('\u{2014}') {
                return false;
            }
            let after_num = self.next_non_num[inner_start].min(inner_end);
            if after_num < inner_end {
                let has_backslash =
                    self.backslash_prefix[inner_end] > self.backslash_prefix[inner_start];
                let has_cjk = self.cjk_prefix[inner_end] > self.cjk_prefix[inner_start];
                if has_cjk && !has_backslash {
                    return false;
                }
                let has_math_op = self.math_op_prefix[inner_end] > self.math_op_prefix[inner_start];
                if bytes[after_num].is_ascii_whitespace() && !has_math_op {
                    return false;
                }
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
                    && idx.is_plausible_inline_tex(slice, bytes, i + 1, close_start)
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
