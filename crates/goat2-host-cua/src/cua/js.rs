//! JavaScript string rules the v1 ports must keep: lengths and slices count UTF-16 code units,
//! and \s, String.prototype.trim and \w use JavaScript's character sets, not Rust's.

/// JavaScript's WhiteSpace and LineTerminator set (what \s, even without the u flag, and trim()
/// match). Rust's char::is_whitespace differs: it has U+0085 and lacks U+FEFF.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// String.prototype.trim.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// String.prototype.length: UTF-16 code units.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// String.prototype.slice(0, units) for units >= 0. A cut through a surrogate pair keeps the
/// whole character out (JavaScript would keep a lone high surrogate, which a Rust string cannot
/// hold).
pub fn utf16_prefix(s: &str, units: usize) -> &str {
    let mut used = 0;
    for (at, c) in s.char_indices() {
        used += c.len_utf16();
        if used > units {
            return &s[..at];
        }
    }
    s
}

/// value.replace(/\s+/gu, " ") with JavaScript's \s.
pub fn collapse_js_space(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if is_js_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// String(n) for the numbers GOAT prints: whole numbers without a fraction, others shortest.
pub fn js_number_string(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{}", n as i128)
    } else {
        format!("{n}")
    }
}

/// Number.prototype.toFixed(1): an exact tie rounds away from zero (Rust's {:.1} rounds it to even).
pub fn js_to_fixed1(n: f64) -> String {
    let twenty = n.abs() * 20.0;
    if twenty.fract() == 0.0 && (twenty as u128) % 2 == 1 {
        let up = (n.abs() * 10.0 + 0.5).floor() / 10.0;
        let sign = if n < 0.0 { "-" } else { "" };
        return format!("{sign}{up:.1}");
    }
    let out = format!("{n:.1}");
    // JavaScript writes negative zero as "0.0".
    if out == "-0.0" { "0.0".to_owned() } else { out }
}

/// Math.round: halves round up (toward positive infinity).
pub fn js_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_string_rules() {
        assert_eq!(js_trim("\u{FEFF} a \u{A0}"), "a");
        assert_eq!(js_trim("\u{85}a"), "\u{85}a");
        assert_eq!(utf16_len("a😀한"), 4);
        assert_eq!(utf16_prefix("a😀b", 2), "a");
        assert_eq!(utf16_prefix("a😀b", 3), "a😀");
        assert_eq!(utf16_prefix("ab", 9), "ab");
        assert_eq!(collapse_js_space("a \t\u{3000}b\u{FEFF}"), "a b ");
    }
}
