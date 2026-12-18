//! Go's `strings` helpers over the raw bytes of headers and tokens, which Go keeps as byte strings.

use goat2_pen_proto::strictjson::fold_eq;

fn is_space_rune(c: char) -> bool {
    // unicode.IsSpace: the White_Space property, which Rust's is_whitespace also follows.
    c.is_whitespace()
}

/// The first rune of `b` and its length, as `utf8.DecodeRune` (an invalid byte is U+FFFD of length 1).
fn first_rune(b: &[u8]) -> (char, usize) {
    let want = match b.first() {
        None => return ('\u{FFFD}', 0),
        Some(c) if *c < 0x80 => return (char::from(*c), 1),
        Some(0xC2..=0xDF) => 2,
        Some(0xE0..=0xEF) => 3,
        Some(0xF0..=0xF4) => 4,
        Some(_) => return ('\u{FFFD}', 1),
    };
    match b.get(..want).map(std::str::from_utf8) {
        Some(Ok(s)) => (s.chars().next().unwrap_or('\u{FFFD}'), want),
        _ => ('\u{FFFD}', 1),
    }
}

/// The last rune of `b` and its length, as `utf8.DecodeLastRune`.
fn last_rune(b: &[u8]) -> (char, usize) {
    let n = b.len();
    if n == 0 {
        return ('\u{FFFD}', 0);
    }
    if b[n - 1] < 0x80 {
        return (char::from(b[n - 1]), 1);
    }
    let lim = n.saturating_sub(4);
    let mut start = n - 1;
    while start > lim && (b[start] & 0xC0) == 0x80 {
        start -= 1;
    }
    let (r, size) = first_rune(&b[start..]);
    if start + size != n {
        return ('\u{FFFD}', 1);
    }
    (r, size)
}

/// `strings.TrimSpace` over bytes.
pub fn trim_space(mut b: &[u8]) -> &[u8] {
    loop {
        let (r, n) = first_rune(b);
        if n == 0 || !is_space_rune(r) {
            break;
        }
        b = &b[n..];
    }
    loop {
        let (r, n) = last_rune(b);
        if n == 0 || !is_space_rune(r) {
            break;
        }
        b = &b[..b.len() - n];
    }
    b
}

/// `strings.TrimLeftFunc(s, unicode.IsSpace)` over bytes.
pub fn trim_left_space(mut b: &[u8]) -> &[u8] {
    loop {
        let (r, n) = first_rune(b);
        if n == 0 || !is_space_rune(r) {
            return b;
        }
        b = &b[n..];
    }
}

/// `strings.TrimSpace` of a string.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space_rune)
}

/// `strings.EqualFold(s, ascii)` with `ascii` an ASCII word: invalid UTF-8 never matches.
pub fn equal_fold(s: &[u8], ascii: &str) -> bool {
    match std::str::from_utf8(s) {
        Ok(s) => fold_eq(s, ascii),
        Err(_) => false,
    }
}

/// A byte string as Go would print it in a Rust `String` (invalid bytes become U+FFFD).
pub fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_space_is_go_trim_space() {
        assert_eq!(trim_space(b"  a b \t\n"), b"a b");
        assert_eq!(trim_space("\u{a0}x\u{3000}".as_bytes()), b"x");
        assert_eq!(trim_space(b"\xff x \xff"), b"\xff x \xff");
        assert_eq!(trim_space(b""), b"");
        assert_eq!(trim("\u{85} y "), "y");
        assert!(equal_fold(b"BeArEr ", "bearer "));
        assert!(equal_fold("anonymou\u{17f}".as_bytes(), "anonymous"));
        assert!(!equal_fold(b"bearer\xff", "bearer "));
    }
}
