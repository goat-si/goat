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
/// Go's strconv.Quote (appendQuotedWith with ASCIIonly and graphicOnly off) for valid UTF-8; a lossily decoded
/// argument loses Go's escapes of its invalid bytes.
pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if crate::isprint::is_print(c) => out.push(c),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if (c as u32) < 0x1_0000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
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
        // runes Go does not print: unassigned, a noncharacter, DEL (review r2 P3)
        assert_eq!(quote("\u{378}\u{fdd0}\u{7f}"), "\"\\u0378\\ufdd0\\x7f\"");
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
