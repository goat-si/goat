//! LaTeX math range extraction over flattened `RichText` display runs.
//!
//! Scans only plain text runs (`RunKind::Text`) that are not inside links or images, so inline
//! code spans (`` `$x$` ``), link text, and escaped dollar signs (`\$`) are never misclassified as
//! formulas. Produces UTF-8 and UTF-16 display ranges ready for `NSRange` and Android `Spannable`.

use goat2_client_markdown::{RichText, RunKind};

use super::types::{FfiMarkdownMathRange, FfiMarkdownSpan};

/// Extracts inline (`$...$`, `\(...\)`) and display (`$$...$$`, `\[...\]`) LaTeX math ranges from
/// `rich`, returning flat display spans in ascending offset order.
pub(crate) fn extract_math_ranges(rich: &RichText) -> Vec<FfiMarkdownMathRange> {
    if rich.text.is_empty() || (!rich.text.contains('$') && !rich.text.contains('\\')) {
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
        if !slice.contains('$') && !slice.contains('\\') {
            continue;
        }
        scan_text_slice(
            slice,
            run.display.byte_start,
            run.display.utf16_start,
            &mut out,
        );
    }
    out
}

fn scan_text_slice(
    slice: &str,
    base_byte: u64,
    base_utf16: u64,
    out: &mut Vec<FfiMarkdownMathRange>,
) {
    let bytes = slice.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut u16_at_i = base_utf16;

    while i < len {
        // Check `\[...\]` (display) and `\(...\)` (inline).
        if bytes[i] == b'\\' && i + 1 < len {
            if bytes[i + 1] == b'['
                && let Some((close_start, close_end)) = find_escaped_close(slice, i + 2, b']')
            {
                let inner = &slice[i + 2..close_start];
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
            } else if bytes[i + 1] == b'('
                && let Some((close_start, close_end)) = find_escaped_close(slice, i + 2, b')')
            {
                let inner = &slice[i + 2..close_start];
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

        // Check `$$...$$` (display) and `$...$` (inline).
        if bytes[i] == b'$' {
            let run_len = bytes[i..].iter().take_while(|&&b| b == b'$').count();
            if run_len == 2
                && let Some(close_start) = find_double_dollar_close(slice, i + 2)
            {
                let inner = &slice[i + 2..close_start];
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
            } else if run_len == 1
                && let Some(close_start) = find_single_dollar_close(slice, i + 1)
            {
                let inner = &slice[i + 1..close_start];
                if is_plausible_inline_tex(inner, slice.as_bytes().get(close_start + 1).copied()) {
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
            // Skip past the entire `$` run if unmatched so `$$` is not re-checked as single `$`.
            u16_at_i += run_len as u64;
            i += run_len;
            continue;
        }

        // Advance one UTF-8 scalar value.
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

fn find_escaped_close(slice: &str, from: usize, close_byte: u8) -> Option<(usize, usize)> {
    let bytes = slice.as_bytes();
    let mut j = from;
    while j + 1 < bytes.len() {
        if bytes[j] == b'\\' {
            if bytes[j + 1] == close_byte {
                return Some((j, j + 2));
            }
            // Skip escaped character (`\\`, `\$`, etc.).
            j += 2;
            continue;
        }
        j += 1;
    }
    None
}

fn find_double_dollar_close(slice: &str, from: usize) -> Option<usize> {
    let bytes = slice.as_bytes();
    let mut j = from;
    while j + 1 < bytes.len() {
        if bytes[j] == b'\\' {
            j += 2;
            continue;
        }
        if bytes[j] == b'$' && bytes[j + 1] == b'$' {
            // Ensure this is an exact `$$` delimiter, not `$$$`.
            let run_len = bytes[j..].iter().take_while(|&&b| b == b'$').count();
            if run_len == 2 {
                return Some(j);
            }
            j += run_len;
            continue;
        }
        j += 1;
    }
    None
}

fn find_single_dollar_close(slice: &str, from: usize) -> Option<usize> {
    let bytes = slice.as_bytes();
    // Opening `$` cannot be followed by whitespace or newline.
    let first = *bytes.get(from)?;
    if first.is_ascii_whitespace() {
        return None;
    }
    let mut j = from;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => {
                j += 2;
                continue;
            }
            b'\n' | b'\r' => return None,
            b'$' => {
                let run_len = bytes[j..].iter().take_while(|&&b| b == b'$').count();
                if run_len == 1 && j > from && !bytes[j - 1].is_ascii_whitespace() {
                    return Some(j);
                }
                j += run_len;
                continue;
            }
            _ => j += 1,
        }
    }
    None
}

/// Guards against pairing ordinary currency expressions such as `$5 and $10`.
fn is_plausible_inline_tex(inner: &str, next_byte: Option<u8>) -> bool {
    if inner.is_empty() {
        return false;
    }
    // Closing `$` followed immediately by an ASCII digit strongly indicates currency (`$5 and $10`).
    if next_byte.is_some_and(|b| b.is_ascii_digit()) {
        return false;
    }
    // Currency pattern like `$5 and $10`: starts with ASCII digits + whitespace without math ops.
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
