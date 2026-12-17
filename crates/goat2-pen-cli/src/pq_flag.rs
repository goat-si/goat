//! Go's process-wide PQ option parsing. Non-UTF-8 OS strings are decoded lossily.
#[derive(Debug, PartialEq, Eq)]
pub enum PqMode {
    Prefer,
    Require,
    Off,
}
pub fn parse(value: &str) -> (PqMode, bool) {
    match value.trim().to_lowercase().as_str() {
        "" | "on" | "prefer" => (PqMode::Prefer, true),
        "require" => (PqMode::Require, true),
        "off" => (PqMode::Off, true),
        _ => (PqMode::Require, false),
    }
}
pub fn strip(args: Vec<String>) -> (Vec<String>, bool) {
    let mut found = false;
    let args = args
        .into_iter()
        .filter(|s| {
            if s == "--require-pq" {
                found = true;
                false
            } else {
                true
            }
        })
        .collect();
    (args, found)
}
/// Go's strconv.IsPrint for what it is not: controls, every space but U+0020, format characters, private use and the
/// two last code points of the BMP (unicode.IsPrint: letters, marks, numbers, punctuation, symbols and ASCII space).
fn go_unprintable(c: char) -> bool {
    let n = c as u32;
    c.is_control()
        || matches!(
            n,
            0xA0 | 0xAD
                | 0x600..=0x605
                | 0x61C
                | 0x6DD
                | 0x70F
                | 0x890..=0x891
                | 0x8E2
                | 0x1680
                | 0x180E
                | 0x2000..=0x200F
                | 0x2028..=0x202F
                | 0x205F..=0x2064
                | 0x2066..=0x206F
                | 0x3000
                | 0xE000..=0xF8FF
                | 0xFEFF
                | 0xFFF9..=0xFFFB
                | 0xFFFE..=0xFFFF
                | 0x110BD
                | 0x110CD
                | 0x13430..=0x1343F
                | 0x1BCA0..=0x1BCA3
                | 0x1D173..=0x1D17A
                | 0xE0001
                | 0xE0020..=0xE007F
                | 0xF0000..=0x10FFFF
        )
}

/// Go's strconv.Quote for valid UTF-8 (a lossily decoded argument loses Go's `\x..` escapes of invalid bytes).
pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            c if c.is_control() && (c as u32) < 128 => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if go_unprintable(c) && (c as u32) < 0x10000 => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c if go_unprintable(c) => out.push_str(&format!("\\U{:08x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cases() {
        assert_eq!(quote("a\"\\\n\x00"), "\"a\\\"\\\\\\n\\x00\"");
        assert_eq!(
            quote("a\u{200b}b\u{a0}\u{85}"),
            "\"a\\u200bb\\u00a0\\u0085\""
        );
        assert_eq!(quote("\u{f0000}é한"), "\"\\U000f0000é한\"");
        assert_eq!(parse(" ON "), (PqMode::Prefer, true));
        assert_eq!(parse("oops"), (PqMode::Require, false));
        assert_eq!(
            strip(vec!["x".into(), "--require-pq".into()]),
            (vec!["x".into()], true)
        );
    }
}
