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
/// Render the common string cases of Go's strconv.Quote.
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
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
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
        assert_eq!(parse(" ON "), (PqMode::Prefer, true));
        assert_eq!(parse("oops"), (PqMode::Require, false));
        assert_eq!(
            strip(vec!["x".into(), "--require-pq".into()]),
            (vec!["x".into()], true)
        );
    }
}
