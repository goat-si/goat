//! Character classification, currency-safe inline `$` validation, and entity/escape decoding
//! helpers shared by the inline Markdown parser.

use super::BACKTICK;
use crate::entities::lookup_entity;

pub(crate) fn is_unicode_punct(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_punctuation();
    }
    matches!(c as u32,
        0x00A1..=0x00A9 | 0x00AB..=0x00AC | 0x00AE..=0x00B1 | 0x00B4 | 0x00B6..=0x00B8 | 0x00BB | 0x00BF
        | 0x00D7 | 0x00F7 | 0x2010..=0x2027 | 0x2030..=0x205E | 0x20A0..=0x20C0 | 0x2100..=0x214F
        | 0x2190..=0x23FF | 0x2500..=0x27BF | 0x2900..=0x2BFF | 0x2E00..=0x2E7F | 0x3001..=0x3003
        | 0x3008..=0x3020 | 0x3030 | 0x303D | 0x30FB | 0xFE10..=0xFE19 | 0xFE30..=0xFE6F | 0xFF01..=0xFF0F
        | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65 | 0xFFE0..=0xFFEE | 0x1F000..=0x1FAFF)
}

/// Hangul, kana, CJK ideographs and CJK punctuation / full-width forms.
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF | 0x2E80..=0x2FDF | 0x3000..=0x303F | 0x3040..=0x30FF | 0x3100..=0x318F
        | 0x31A0..=0x31FF | 0x3200..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
}

/// Currency-safe plausibility gate for single-dollar `$inner$` spans in `t[inner_start..close]`.
///
/// Rejects currency patterns (`$100-$200`, `$10/$20`, `$100–$200`, `$5 and $10`, `$100-$USD`,
/// `$10/$mo`, `$100-$200($x$)`, `$100은($x$)`) while preserving legitimate inline math (`$x^2$`,
/// `$1 + 1 = 2$`, `$2x + 3y$`, `$10^6$`, `$x$입니다`, `**확률 $p$**로`).
pub(crate) fn is_currency_safe_inline_dollar(t: &str, inner_start: usize, close: usize) -> bool {
    let b = t.as_bytes();
    if inner_start >= close
        || b[inner_start].is_ascii_whitespace()
        || b[close - 1].is_ascii_whitespace()
    {
        return false;
    }
    if b[inner_start..close].contains(&b'\n') {
        return false;
    }
    // A closing single `$` is never immediately followed by an ASCII alphanumeric or `_`
    // (rejects `$100-$200`, `$10/$20`, `$100-$USD`, `$10/$mo`; allows `$x$입니다`, `$x$,`, `$x$)`).
    if b.get(close + 1)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return false;
    }
    // Never end an inline formula on a dangling opening bracket/paren like `$200($` before `$x$`.
    if matches!(b[close - 1], b'(' | b'[') {
        return false;
    }
    if b[inner_start].is_ascii_digit() {
        // Reject dangling connectors right before the closing `$` (`$100-$`, `$10/$`, `$100,$`, `$100–$`).
        if matches!(b[close - 1], b'-' | b'+' | b'/' | b',' | b';' | b':' | b'~') {
            return false;
        }
        let inner = &t[inner_start..close];
        if inner.ends_with('\u{2013}') || inner.ends_with('\u{2014}') {
            return false;
        }
        // Scan past leading currency digits `[0-9.,]+`.
        let mut after_num = inner_start;
        while after_num < close
            && (b[after_num].is_ascii_digit() || matches!(b[after_num], b'.' | b','))
        {
            after_num += 1;
        }
        if after_num < close {
            let has_backslash = b[inner_start..close].contains(&b'\\');
            if !has_backslash && inner.chars().any(is_cjk) {
                return false;
            }
            if b[after_num].is_ascii_whitespace() {
                let has_math_op = b[inner_start..close].iter().any(|&c| {
                    matches!(
                        c,
                        b'\\'
                            | b'^'
                            | b'_'
                            | b'='
                            | b'+'
                            | b'-'
                            | b'*'
                            | b'/'
                            | b'<'
                            | b'>'
                            | b'{'
                            | b'}'
                    )
                });
                if !has_math_op {
                    return false;
                }
            }
        }
    }
    true
}

/// (left-flanking, right-flanking) for a delimiter run between `before` and `after` (`\n` at the
/// edges). A CJK character on the far side counts like whitespace next to punctuation.
pub(super) fn flanking(before: char, after: char) -> (bool, bool) {
    let (bw, aw) = (before.is_whitespace(), after.is_whitespace());
    let (bp, ap) = (is_unicode_punct(before), is_unicode_punct(after));
    let left = !aw && (!ap || bw || bp || is_cjk(before));
    let right = !bw && (!bp || aw || ap || is_cjk(after));
    (left, right)
}

pub(super) fn is_special(b: u8) -> bool {
    matches!(
        b,
        b'\n' | b'\\' | BACKTICK | b'$' | b'*' | b'_' | b'~' | b'[' | b'!' | b']' | b'<' | b'&'
    )
}

pub(super) fn is_autolink_letter(b: u8) -> bool {
    matches!(b, b'h' | b'H' | b'w' | b'W' | b'g' | b'G' | b'c' | b'C')
}

/// Decodes backslash escapes and entities (link destinations and titles, code info strings).
pub(crate) fn decode_text(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut copied = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if b.get(i + 1).is_some_and(|c| c.is_ascii_punctuation()) => {
                out.push_str(&s[copied..i]);
                out.push(b[i + 1] as char);
                i += 2;
                copied = i;
            }
            b'&' => match parse_entity(b, i) {
                Some((decoded, end)) => {
                    out.push_str(&s[copied..i]);
                    out.push_str(&decoded);
                    i = end;
                    copied = i;
                }
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    out.push_str(&s[copied..]);
    out
}

/// `&name;`, `&#123;` or `&#x1F600;` at `p`: the decoded text and the end. Scans at most 33 bytes.
pub(super) fn parse_entity(b: &[u8], p: usize) -> Option<(String, usize)> {
    let mut i = p + 1;
    if b.get(i) == Some(&b'#') {
        i += 1;
        let hex = matches!(b.get(i), Some(b'x' | b'X'));
        if hex {
            i += 1;
        }
        let start = i;
        let max = if hex { 6 } else { 7 };
        while i < b.len()
            && i - start < max
            && (if hex {
                b[i].is_ascii_hexdigit()
            } else {
                b[i].is_ascii_digit()
            })
        {
            i += 1;
        }
        if i == start || b.get(i) != Some(&b';') {
            return None;
        }
        let digits = std::str::from_utf8(&b[start..i]).ok()?;
        let code = u32::from_str_radix(digits, if hex { 16 } else { 10 }).ok()?;
        let c = if code == 0 {
            '\u{FFFD}'
        } else {
            char::from_u32(code).unwrap_or('\u{FFFD}')
        };
        return Some((c.to_string(), i + 1));
    }
    let start = i;
    while i < b.len() && i - start < 32 && b[i].is_ascii_alphanumeric() {
        i += 1;
    }
    if i == start || b.get(i) != Some(&b';') || !b[start].is_ascii_alphabetic() {
        return None;
    }
    let name = std::str::from_utf8(&b[start..i]).ok()?;
    lookup_entity(name).map(|v| (v.to_string(), i + 1))
}
