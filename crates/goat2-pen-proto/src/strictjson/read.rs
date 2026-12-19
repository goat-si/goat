//! Reading: Go's syntax and string rules, and Go's `strictjson` member checks.

use zeroize::{Zeroize as _, Zeroizing};

use super::*;

/// Parses one JSON value that must fill `input` (surrounding whitespace allowed), as `json.Unmarshal` validates it.
pub fn parse(input: &[u8]) -> Result<Value, Error> {
    let mut p = Parser { b: input, i: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.b.len() {
        return err("invalid character after top-level value");
    }
    Ok(v)
}

/// Parses the first JSON value of `input` as a `json.Decoder` does, and reports what follows it: Go's `Decoder.More`
/// is true when the next non-space byte exists and is neither `]` nor `}`.
fn parse_first(input: &[u8]) -> Result<(Value, bool), Error> {
    let mut p = Parser { b: input, i: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    let more = p.i < p.b.len() && p.b[p.i] != b']' && p.b[p.i] != b'}';
    Ok((v, more))
}

/// Go's scanner refuses nesting deeper than 10000.
pub(super) const MAX_DEPTH: usize = 10_000;

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

enum ParseFrame {
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>, String),
}

impl Drop for ParseFrame {
    fn drop(&mut self) {
        match self {
            ParseFrame::Arr(_) => {}
            ParseFrame::Obj(members, key) => {
                key.zeroize();
                for (k, _) in members.iter_mut() {
                    k.zeroize();
                }
            }
        }
    }
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn lit(&mut self, word: &[u8], v: Value) -> Result<Value, Error> {
        if self.b[self.i..].starts_with(word) {
            self.i += word.len();
            Ok(v)
        } else {
            err("invalid literal")
        }
    }

    /// An object key and its colon, leaving the reader at the member's value.
    fn key(&mut self) -> Result<String, Error> {
        self.ws();
        if self.peek() != Some(b'"') {
            return err("invalid character looking for beginning of object key string");
        }
        let mut k = Zeroizing::new(self.string()?);
        self.ws();
        if self.peek() != Some(b':') {
            return err("invalid character after object key");
        }
        self.i += 1;
        self.ws();
        Ok(std::mem::take(&mut *k))
    }

    /// One value, with an explicit stack of open arrays and objects.
    fn value(&mut self) -> Result<Value, Error> {
        let mut stack: Vec<ParseFrame> = Vec::new();
        loop {
            self.ws();
            let mut v = match self.peek() {
                None => return err("unexpected end of JSON input"),
                Some(c @ (b'{' | b'[')) => {
                    if stack.len() >= MAX_DEPTH {
                        return err("exceeded max depth");
                    }
                    self.i += 1;
                    self.ws();
                    if c == b'[' && self.peek() == Some(b']') {
                        self.i += 1;
                        Value::Array(Vec::new())
                    } else if c == b'{' && self.peek() == Some(b'}') {
                        self.i += 1;
                        Value::Object(Vec::new())
                    } else {
                        let frame = if c == b'[' {
                            ParseFrame::Arr(Vec::new())
                        } else {
                            ParseFrame::Obj(Vec::new(), self.key()?)
                        };
                        stack.push(frame);
                        continue;
                    }
                }
                Some(b'"') => Value::String(self.string()?),
                Some(b't') => self.lit(b"true", Value::Bool(true))?,
                Some(b'f') => self.lit(b"false", Value::Bool(false))?,
                Some(b'n') => self.lit(b"null", Value::Null)?,
                Some(c) if c == b'-' || c.is_ascii_digit() => self.number()?,
                Some(_) => return err("invalid character looking for beginning of value"),
            };
            // Attach the finished value to its container, closing every container that ends here.
            loop {
                let close = match stack.last_mut() {
                    None => return Ok(v),
                    Some(ParseFrame::Arr(items)) => {
                        items.push(v);
                        self.ws();
                        match self.peek() {
                            Some(b',') => {
                                self.i += 1;
                                break;
                            }
                            Some(b']') => true,
                            _ => return err("invalid character after array element"),
                        }
                    }
                    Some(ParseFrame::Obj(members, key)) => {
                        members.push((std::mem::take(key), v));
                        self.ws();
                        match self.peek() {
                            Some(b',') => {
                                self.i += 1;
                                *key = self.key()?;
                                break;
                            }
                            Some(b'}') => true,
                            _ => return err("invalid character after object key:value pair"),
                        }
                    }
                };
                debug_assert!(close);
                self.i += 1;
                v = match stack.pop() {
                    Some(mut frame) => match &mut frame {
                        ParseFrame::Arr(items) => Value::Array(std::mem::take(items)),
                        ParseFrame::Obj(members, _) => Value::Object(std::mem::take(members)),
                    },
                    None => return err("unbalanced container"),
                };
            }
        }
    }

    fn digits(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
    }

    fn number(&mut self) -> Result<Value, Error> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(c) if c.is_ascii_digit() => self.digits(),
            _ => return err("invalid character in numeric literal"),
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            if !self.peek().is_some_and(|c| c.is_ascii_digit()) {
                return err("invalid character after decimal point in numeric literal");
            }
            self.digits();
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !self.peek().is_some_and(|c| c.is_ascii_digit()) {
                return err("invalid character in exponent of numeric literal");
            }
            self.digits();
        }
        let text =
            std::str::from_utf8(&self.b[start..self.i]).map_err(|_| Error("number".into()))?;
        Ok(Value::Number(text.to_owned()))
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let Some(h) = self.b.get(self.i..self.i + 4) else {
            return err("invalid character in \\u hexadecimal character escape");
        };
        let mut n = 0u32;
        for &c in h {
            let d = char::from(c)
                .to_digit(16)
                .ok_or_else(|| Error("invalid \\u escape".into()))?;
            n = n * 16 + d;
        }
        self.i += 4;
        Ok(n)
    }

    /// Computes an exact upper bound on the decoded UTF-8 byte length of the string literal starting at `self.i`
    /// (just after the opening `"`) so the output buffer is allocated once without intermediate reallocations.
    fn string_capacity_bound(&self) -> usize {
        let mut j = self.i;
        let mut cap = 0usize;
        while j < self.b.len() {
            match self.b[j] {
                b'"' => break,
                b'\\' => {
                    j += 1;
                    if j >= self.b.len() {
                        break;
                    }
                    if self.b[j] == b'u' {
                        cap += 4;
                        j = (j + 5).min(self.b.len());
                    } else {
                        cap += 1;
                        j += 1;
                    }
                }
                c if c < 0x80 => {
                    cap += 1;
                    j += 1;
                }
                _ => {
                    // Valid multi-byte UTF-8 or replacement U+FFFD (3 bytes) per bad byte.
                    cap += 3;
                    j += 1;
                }
            }
        }
        cap
    }

    /// A string literal, unquoted as Go's `unquote` does.
    fn string(&mut self) -> Result<String, Error> {
        self.i += 1;
        let mut out = Zeroizing::new(String::with_capacity(self.string_capacity_bound()));
        loop {
            let Some(c) = self.peek() else {
                return err("unexpected end of JSON input in string");
            };
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(std::mem::take(&mut *out));
                }
                b'\\' => {
                    self.i += 1;
                    let Some(e) = self.peek() else {
                        return err("unexpected end of JSON input in escape");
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
                        b'u' => {
                            let r = self.hex4()?;
                            if (0xD800..0xE000).contains(&r) {
                                // A high surrogate followed by an escaped low one is one rune; anything else is U+FFFD and
                                // the next escape is read on its own.
                                if r < 0xDC00
                                    && self.b.get(self.i) == Some(&b'\\')
                                    && self.b.get(self.i + 1) == Some(&b'u')
                                {
                                    let save = self.i;
                                    self.i += 2;
                                    let r2 = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&r2) {
                                        let cp = 0x10000 + ((r - 0xD800) << 10) + (r2 - 0xDC00);
                                        out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                        continue;
                                    }
                                    self.i = save;
                                }
                                out.push('\u{FFFD}');
                            } else {
                                out.push(char::from_u32(r).unwrap_or('\u{FFFD}'));
                            }
                        }
                        _ => return err("invalid character in string escape code"),
                    }
                }
                c if c < 0x20 => return err("invalid character in string literal"),
                c if c < 0x80 => {
                    out.push(char::from(c));
                    self.i += 1;
                }
                _ => {
                    let (ch, n) = decode_rune(&self.b[self.i..]);
                    out.push(ch);
                    self.i += n;
                }
            }
        }
    }
}

/// Go's `utf8.DecodeRune` on a non-ASCII lead: the rune and its width, or U+FFFD and width 1 for any invalid byte.
fn decode_rune(b: &[u8]) -> (char, usize) {
    let want = match b[0] {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return ('\u{FFFD}', 1),
    };
    match b.get(..want).map(std::str::from_utf8) {
        Some(Ok(s)) => (s.chars().next().unwrap_or('\u{FFFD}'), want),
        _ => ('\u{FFFD}', 1),
    }
}

/// Go's `utf8.Valid`.
pub fn utf8_valid(b: &[u8]) -> bool {
    std::str::from_utf8(b).is_ok()
}

// ---- Go's strictjson -------------------------------------------------------------------------------------------

/// `strictjson.Keys`: an object's member names in order; a duplicate name is an error. Like Go's decoder it reads the
/// first value only and refuses trailing data unless it starts with `]` or `}`.
pub fn keys(b: &[u8]) -> Result<Vec<String>, Error> {
    let (v, more) = parse_first(b)?;
    let Value::Object(members) = &v else {
        return err("not an object");
    };
    let mut out: Vec<String> = Vec::with_capacity(members.len());
    for (k, _) in members {
        if out.contains(k) {
            return err(format!("duplicate member {k:?}"));
        }
        out.push(k.clone());
    }
    if more {
        return err("trailing data");
    }
    Ok(out)
}

/// `strictjson.ExactKeys`: `b` is an object whose member names are all in `allowed`, each once.
pub fn exact_keys(b: &[u8], allowed: &[&str]) -> Result<(), Error> {
    for k in keys(b)? {
        if !allowed.contains(&k.as_str()) {
            return err(format!("unknown member {k:?}"));
        }
    }
    Ok(())
}

/// `strictjson.Unmarshal`'s checks: exact, case-sensitive member names from `names`, no duplicates, no trailing data
/// (with the decoder's `]`/`}` exception). Returns the object for a typed decode.
pub fn unmarshal_exact(b: &[u8], names: &[&str]) -> Result<Value, Error> {
    exact_keys(b, names)?;
    let (v, more) = parse_first(b)?;
    if more {
        return err("trailing data");
    }
    Ok(v)
}

/// `strictjson.UnmarshalNested`'s checks: unknown names are ignored, but a duplicate name or one that differs from a
/// known name only by case is refused; then the whole input is parsed as `json.Unmarshal` does.
pub fn unmarshal_nested(b: &[u8], names: &[&str]) -> Result<Value, Error> {
    for k in keys(b)? {
        if names.contains(&k.as_str()) {
            continue;
        }
        if let Some(n) = names.iter().find(|n| fold_eq(&k, n)) {
            return err(format!("member {k:?} differs from {n:?} only by case"));
        }
    }
    parse(b)
}

/// Go's case folding of member names (`strings.EqualFold`, and `encoding/json`'s `foldName`, which agree) against an
/// ASCII field name: ASCII letters match either case, `ſ` (U+017F) matches `s`, `K` (U+212A) matches `k`, nothing else
/// outside ASCII matches an ASCII byte.
pub fn fold_eq(key: &str, name: &str) -> bool {
    let mut nb = name.bytes();
    for c in key.chars() {
        let Some(n) = nb.next() else {
            return false;
        };
        let n = n.to_ascii_uppercase();
        let ok = match c {
            c if c.is_ascii() => u8::try_from(c).is_ok_and(|b| b.to_ascii_uppercase() == n),
            '\u{17F}' => n == b'S',
            '\u{212A}' => n == b'K',
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    nb.next().is_none()
}
