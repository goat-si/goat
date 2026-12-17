//! Go's text rules this crate shares. First the part of Go's `encoding/json` the `addrs` record needs, so Rust
//! accepts, refuses and writes exactly what Go does: the scanner's grammar (`encoding/json/scanner.go`), `unquote`
//! (invalid UTF-8 and lone surrogates become U+FFFD, `decode.go`), case-folded member names (`fold.go`) and
//! `appendString` with HTML escaping (`encode.go`); a record is at most 1,024 bytes, so the recursion depth stays
//! below 512. Then Go's lossy view of raw bytes and `strings.ToLower`, which the mDNS and MagicDNS names use.

/// A parsed JSON value. Numbers keep their source text; objects keep every member in order, duplicates included.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    /// The JSON type name Go's `UnmarshalTypeError` reports.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }
}

/// Parses one JSON text with only whitespace around it, as `json.Unmarshal`'s validity scan requires.
pub(crate) fn parse(input: &[u8]) -> Result<Value, String> {
    let mut p = Parser { s: input, i: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.s.len() {
        return Err(format!(
            "invalid character after top-level value at offset {}",
            p.i
        ));
    }
    Ok(v)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.s.get(self.i) {
            self.i += 1;
        }
    }

    fn err<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("{what} at offset {}", self.i))
    }

    fn value(&mut self) -> Result<Value, String> {
        match self.s.get(self.i) {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b't') => self.literal(b"true", Value::Bool(true)),
            Some(b'f') => self.literal(b"false", Value::Bool(false)),
            Some(b'n') => self.literal(b"null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => self.err("invalid character looking for beginning of value"),
            None => self.err("unexpected end of JSON input"),
        }
    }

    fn literal(&mut self, word: &[u8], v: Value) -> Result<Value, String> {
        if self.s[self.i..].starts_with(word) {
            self.i += word.len();
            Ok(v)
        } else {
            self.err("invalid literal")
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.i;
        while let Some(b'0'..=b'9') = self.s.get(self.i) {
            self.i += 1;
        }
        self.i - start
    }

    fn number(&mut self) -> Result<Value, String> {
        let start = self.i;
        if self.s[self.i] == b'-' {
            self.i += 1;
        }
        match self.s.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return self.err("invalid character in numeric literal"),
        }
        if self.s.get(self.i) == Some(&b'.') {
            self.i += 1;
            if self.digits() == 0 {
                return self.err("invalid character after decimal point in numeric literal");
            }
        }
        if let Some(b'e' | b'E') = self.s.get(self.i) {
            self.i += 1;
            if let Some(b'+' | b'-') = self.s.get(self.i) {
                self.i += 1;
            }
            if self.digits() == 0 {
                return self.err("invalid character in exponent of numeric literal");
            }
        }
        // The slice is ASCII by construction.
        Ok(Value::Number(
            String::from_utf8_lossy(&self.s[start..self.i]).into_owned(),
        ))
    }

    fn array(&mut self) -> Result<Value, String> {
        self.i += 1;
        self.ws();
        let mut items = Vec::new();
        if self.s.get(self.i) == Some(&b']') {
            self.i += 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.ws();
            items.push(self.value()?);
            self.ws();
            match self.s.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Value::Array(items));
                }
                _ => return self.err("invalid character after array element"),
            }
        }
    }

    fn object(&mut self) -> Result<Value, String> {
        self.i += 1;
        self.ws();
        let mut members = Vec::new();
        if self.s.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Ok(Value::Object(members));
        }
        loop {
            self.ws();
            if self.s.get(self.i) != Some(&b'"') {
                return self.err("invalid character looking for beginning of object key string");
            }
            let key = self.string()?;
            self.ws();
            if self.s.get(self.i) != Some(&b':') {
                return self.err("invalid character after object key");
            }
            self.i += 1;
            self.ws();
            let v = self.value()?;
            members.push((key, v));
            self.ws();
            match self.s.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Value::Object(members));
                }
                _ => return self.err("invalid character after object key:value pair"),
            }
        }
    }

    /// One string token: the scanner's checks, then Go's `unquote`.
    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out = String::new();
        loop {
            let Some(&c) = self.s.get(self.i) else {
                return self.err("unexpected end of JSON input");
            };
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(out);
                }
                0..=0x1f => return self.err("invalid character in string literal"),
                b'\\' => {
                    self.i += 1;
                    let Some(&e) = self.s.get(self.i) else {
                        return self.err("unexpected end of JSON input");
                    };
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => self.unicode_escape(&mut out)?,
                        _ => return self.err("invalid character in string escape code"),
                    }
                }
                0x20..=0x7f => {
                    out.push(c as char);
                    self.i += 1;
                }
                _ => {
                    let (ch, n) = decode_rune(&self.s[self.i..]);
                    out.push(ch);
                    self.i += n;
                }
            }
        }
    }

    /// The four hex digits after `\\u` (already consumed). A high surrogate followed by an escaped low one is a pair;
    /// any other surrogate is U+FFFD and the next escape is read on its own (`decode.go` `unquoteBytes`).
    fn unicode_escape(&mut self, out: &mut String) -> Result<(), String> {
        let Some(r) = self.hex4(self.i) else {
            return self.err("invalid character in \\u hexadecimal character escape");
        };
        self.i += 4;
        if !(0xD800..0xE000).contains(&r) {
            out.push(char::from_u32(r).unwrap_or('\u{FFFD}'));
            return Ok(());
        }
        let low = if self.s.get(self.i) == Some(&b'\\') && self.s.get(self.i + 1) == Some(&b'u') {
            self.hex4(self.i + 2)
        } else {
            None
        };
        match low {
            Some(lo) if (0xD800..0xDC00).contains(&r) && (0xDC00..0xE000).contains(&lo) => {
                let cp = 0x10000 + ((r - 0xD800) << 10) + (lo - 0xDC00);
                out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                self.i += 6;
            }
            _ => out.push('\u{FFFD}'),
        }
        Ok(())
    }

    fn hex4(&self, at: usize) -> Option<u32> {
        let h = self.s.get(at..at + 4)?;
        let mut r = 0u32;
        for &c in h {
            r = r * 16 + (c as char).to_digit(16)?;
        }
        Some(r)
    }
}

/// Go's `utf8.DecodeRune` for a non-ASCII lead byte: a valid sequence, or U+FFFD consuming one byte.
pub(crate) fn decode_rune(s: &[u8]) -> (char, usize) {
    let n = match s.first() {
        Some(0xC2..=0xDF) => 2,
        Some(0xE0..=0xEF) => 3,
        Some(0xF0..=0xF4) => 4,
        _ => return ('\u{FFFD}', 1),
    };
    match s.get(..n).map(std::str::from_utf8) {
        Some(Ok(text)) => (text.chars().next().unwrap_or('\u{FFFD}'), n),
        _ => ('\u{FFFD}', 1),
    }
}

/// Go's view of raw bytes as text: every byte that does not start a valid UTF-8 sequence becomes one U+FFFD, as
/// `strings.Map`, `json.Marshal` and `range` over a string do.
pub(crate) fn lossy(s: &[u8]) -> String {
    match std::str::from_utf8(s) {
        Ok(text) => text.to_owned(),
        Err(_) => {
            let mut out = String::with_capacity(s.len() + 8);
            let mut i = 0;
            while i < s.len() {
                if s[i] < 0x80 {
                    out.push(s[i] as char);
                    i += 1;
                } else {
                    let (ch, n) = decode_rune(&s[i..]);
                    out.push(ch);
                    i += n;
                }
            }
            out
        }
    }
}

/// Go's `strings.ToLower` (`unicode.ToLower` per rune, the simple mapping): U+0130 lowercases to 'i' in Go where
/// std's full mapping gives two runes, and U+212A (Kelvin) to 'k'. Shared by the mDNS and MagicDNS name rules.
pub(crate) fn go_to_lower(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii() {
                c.to_ascii_lowercase()
            } else if c == '\u{130}' {
                'i'
            } else {
                let mut lower = c.to_lowercase();
                match (lower.next(), lower.next()) {
                    (Some(l), None) => l,
                    _ => c,
                }
            }
        })
        .collect()
}

/// Whether a member name selects the struct field named `field` (an ASCII lowercase tag): the exact name or the
/// same name under Unicode simple case folding (`fold.go`). The only non-ASCII runes that fold onto ASCII letters are
/// U+017F (s) and U+212A (k).
pub(crate) fn key_matches(key: &str, field: &str) -> bool {
    if key == field {
        return true;
    }
    let mut want = field.bytes();
    for ch in key.chars() {
        let folded = match ch {
            'A'..='Z' => ch.to_ascii_lowercase(),
            '\u{17F}' => 's',
            '\u{212A}' => 'k',
            _ if ch.is_ascii() => ch,
            _ => return false,
        };
        if want.next() != Some(folded as u8) {
            return false;
        }
    }
    want.next().is_none()
}

/// Go's `appendString(dst, s, escapeHTML=true)`.
pub(crate) fn append_string(dst: &mut Vec<u8>, s: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    dst.push(b'"');
    for ch in s.chars() {
        match ch {
            '\\' | '"' => {
                dst.push(b'\\');
                dst.push(ch as u8);
            }
            '\u{8}' => dst.extend_from_slice(b"\\b"),
            '\u{c}' => dst.extend_from_slice(b"\\f"),
            '\n' => dst.extend_from_slice(b"\\n"),
            '\r' => dst.extend_from_slice(b"\\r"),
            '\t' => dst.extend_from_slice(b"\\t"),
            '\u{0}'..='\u{1f}' | '<' | '>' | '&' => {
                let b = ch as u8;
                dst.extend_from_slice(b"\\u00");
                dst.push(HEX[(b >> 4) as usize]);
                dst.push(HEX[(b & 0xF) as usize]);
            }
            '\u{2028}' => dst.extend_from_slice(b"\\u2028"),
            '\u{2029}' => dst.extend_from_slice(b"\\u2029"),
            _ => {
                let mut buf = [0u8; 4];
                dst.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    dst.push(b'"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unquote_matches_go() {
        assert_eq!(
            parse(br#""\ud83d\ude00""#).unwrap(),
            Value::String("\u{1F600}".into())
        );
        assert_eq!(
            parse(br#""\ud800x""#).unwrap(),
            Value::String("\u{FFFD}x".into())
        );
        assert_eq!(
            parse(br#""\udc00\ud800\udc00""#).unwrap(),
            Value::String("\u{FFFD}\u{10000}".into())
        );
        assert_eq!(
            parse(b"\"\xe2\x82\"").unwrap(),
            Value::String("\u{FFFD}\u{FFFD}".into())
        );
        assert!(parse(br#""\'""#).is_err());
        assert!(parse(b"\"\x01\"").is_err());
        assert!(parse(b"01").is_err());
        assert!(parse(b"{} x").is_err());
    }

    #[test]
    fn append_string_escapes_like_go() {
        let mut out = Vec::new();
        append_string(&mut out, "<a&b>\"\\\u{1}\u{8}\u{2028}\u{7f}\u{e9}");
        assert_eq!(
            out,
            "\"\\u003ca\\u0026b\\u003e\\\"\\\\\\u0001\\b\\u2028\u{7f}\u{e9}\"".as_bytes()
        );
    }
}
