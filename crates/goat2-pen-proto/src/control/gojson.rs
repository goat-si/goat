//! JSON scanner matching the wire grammar of Go's encoding/json.
//!
//! Go reference: `encoding/json/scanner.go` (max depth 10000),
//! `encoding/json/decode.go` (unquoteBytes).

use zeroize::Zeroize as _;

/// JSON value retaining object order, duplicate keys, and number spelling.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

/// Drops children iteratively (no recursion at any depth) and wipes every string and member name, since a control
/// line can carry credentials (tokens, PSKs, codes).
impl Drop for Value {
    fn drop(&mut self) {
        fn drain(value: &mut Value, pending: &mut Vec<Value>) {
            match value {
                Value::String(text) | Value::Number(text) => text.zeroize(),
                Value::Array(items) => pending.append(items),
                Value::Object(items) => pending.extend(items.drain(..).map(|(mut name, value)| {
                    name.zeroize();
                    value
                })),
                _ => {}
            }
        }
        let mut pending = Vec::new();
        drain(self, &mut pending);
        while let Some(mut value) = pending.pop() {
            drain(&mut value, &mut pending);
        }
    }
}

/// A malformed JSON document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error;

#[derive(Debug)]
enum Frame {
    Array(Vec<Value>, u8),
    Object(Vec<(String, Value)>, u8, String),
}

fn whitespace(bytes: &[u8], i: &mut usize) {
    while matches!(bytes.get(*i), Some(b' ' | b'\t' | b'\r' | b'\n')) {
        *i += 1;
    }
}

fn hex4(bytes: &[u8], i: usize) -> Result<u16, Error> {
    let mut n = 0u16;
    for &c in bytes.get(i..i + 4).ok_or(Error)? {
        n = n * 16
            + match c {
                b'0'..=b'9' => u16::from(c - b'0'),
                b'a'..=b'f' => u16::from(c - b'a' + 10),
                b'A'..=b'F' => u16::from(c - b'A' + 10),
                _ => return Err(Error),
            };
    }
    Ok(n)
}

/// The first UTF-8 character of bytes, looking at no more than its 4 bytes (so a long non-ASCII line costs linear
/// time); None when it is not a complete, valid character.
fn decode_rune(bytes: &[u8]) -> Option<char> {
    let window = &bytes[..bytes.len().min(4)];
    let valid = match std::str::from_utf8(window) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&window[..e.valid_up_to()]).ok()?,
    };
    valid.chars().next()
}

/// The bytes of a string body before its closing quote (all of them when it has none).
fn raw_len(body: &[u8]) -> usize {
    let mut i = 0;
    while let Some(&b) = body.get(i) {
        match b {
            b'"' => return i,
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    body.len()
}

fn string(bytes: &[u8], i: &mut usize) -> Result<String, Error> {
    if bytes.get(*i) != Some(&b'"') {
        return Err(Error);
    }
    *i += 1;
    // Sized up front so the text never moves to a larger buffer and leaves a copy behind: each input byte yields at
    // most 3 output bytes (one invalid byte becomes U+FFFD), and the string ends at the first unescaped quote.
    let mut out = String::with_capacity(3 * raw_len(&bytes[*i..]));
    while let Some(&b) = bytes.get(*i) {
        *i += 1;
        match b {
            b'"' => return Ok(out),
            0..=31 => return Err(Error),
            b'\\' => {
                let c = *bytes.get(*i).ok_or(Error)?;
                *i += 1;
                match c {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let a = hex4(bytes, *i)?;
                        *i += 4;
                        let mut cp = u32::from(a);
                        if (0xd800..=0xdbff).contains(&a)
                            && bytes.get(*i..*i + 2) == Some(b"\\u")
                            && let Ok(b) = hex4(bytes, *i + 2)
                            && (0xdc00..=0xdfff).contains(&b)
                        {
                            cp = 0x10000 + ((u32::from(a) - 0xd800) << 10) + u32::from(b) - 0xdc00;
                            *i += 6;
                        }
                        out.push(char::from_u32(cp).unwrap_or('\u{fffd}'));
                    }
                    _ => return Err(Error),
                }
            }
            32..=127 => out.push(char::from(b)),
            _ => {
                let start = *i - 1;
                match decode_rune(&bytes[start..]) {
                    Some(c) => {
                        out.push(c);
                        *i = start + c.len_utf8();
                    }
                    // utf8.DecodeRune's (RuneError, 1): one byte becomes U+FFFD.
                    None => out.push('\u{fffd}'),
                }
            }
        }
    }
    Err(Error)
}

fn atom(bytes: &[u8], i: &mut usize) -> Result<Value, Error> {
    let start = *i;
    match bytes.get(*i).copied().ok_or(Error)? {
        b'"' => return Ok(Value::String(string(bytes, i)?)),
        b'n' if bytes.get(*i..*i + 4) == Some(b"null") => {
            *i += 4;
            return Ok(Value::Null);
        }
        b't' if bytes.get(*i..*i + 4) == Some(b"true") => {
            *i += 4;
            return Ok(Value::Bool(true));
        }
        b'f' if bytes.get(*i..*i + 5) == Some(b"false") => {
            *i += 5;
            return Ok(Value::Bool(false));
        }
        b'-' | b'0'..=b'9' => {}
        _ => return Err(Error),
    }
    if bytes.get(*i) == Some(&b'-') {
        *i += 1;
    }
    match bytes.get(*i) {
        Some(b'0') => *i += 1,
        Some(b'1'..=b'9') => {
            *i += 1;
            while matches!(bytes.get(*i), Some(b'0'..=b'9')) {
                *i += 1;
            }
        }
        _ => return Err(Error),
    }
    if bytes.get(*i) == Some(&b'.') {
        *i += 1;
        let n = *i;
        while matches!(bytes.get(*i), Some(b'0'..=b'9')) {
            *i += 1;
        }
        if *i == n {
            return Err(Error);
        }
    }
    if matches!(bytes.get(*i), Some(b'e' | b'E')) {
        *i += 1;
        if matches!(bytes.get(*i), Some(b'+' | b'-')) {
            *i += 1;
        }
        let n = *i;
        while matches!(bytes.get(*i), Some(b'0'..=b'9')) {
            *i += 1;
        }
        if *i == n {
            return Err(Error);
        }
    }
    Ok(Value::Number(
        std::str::from_utf8(&bytes[start..*i])
            .map_err(|_| Error)?
            .to_owned(),
    ))
}

/// Parse a complete document without recursive descent, with Go's 10,000-container limit.
pub fn parse(bytes: &[u8]) -> Result<Value, Error> {
    let mut stack: Vec<Frame> = Vec::new();
    let mut value: Option<Value> = None;
    let mut i = 0;
    let mut need_value = true;
    loop {
        whitespace(bytes, &mut i);
        if need_value {
            match bytes.get(i) {
                Some(b'[') => {
                    if stack.len() >= 10_000 {
                        return Err(Error);
                    }
                    i += 1;
                    stack.push(Frame::Array(Vec::new(), 0));
                    need_value = false;
                    continue;
                }
                Some(b'{') => {
                    if stack.len() >= 10_000 {
                        return Err(Error);
                    }
                    i += 1;
                    stack.push(Frame::Object(Vec::new(), 0, String::new()));
                    need_value = false;
                    continue;
                }
                _ => {
                    value = Some(atom(bytes, &mut i)?);
                    need_value = false;
                }
            }
        }
        if let Some(v) = value.take() {
            match stack.last_mut() {
                Some(Frame::Array(items, state)) if *state == 1 => {
                    items.push(v);
                    *state = 2;
                }
                Some(Frame::Object(items, state, key)) if *state == 2 => {
                    items.push((std::mem::take(key), v));
                    *state = 3;
                }
                None => {
                    whitespace(bytes, &mut i);
                    return if i == bytes.len() { Ok(v) } else { Err(Error) };
                }
                _ => return Err(Error),
            }
        }
        whitespace(bytes, &mut i);
        match stack.last_mut().ok_or(Error)? {
            Frame::Array(_, state) if *state == 0 || *state == 1 => {
                if *state == 0 && bytes.get(i) == Some(&b']') {
                    i += 1;
                    let Frame::Array(items, _) = stack.pop().ok_or(Error)? else {
                        return Err(Error);
                    };
                    value = Some(Value::Array(items));
                } else {
                    *state = 1;
                    need_value = true;
                }
            }
            Frame::Array(_, state) => match bytes.get(i) {
                Some(b',') => {
                    i += 1;
                    *state = 1;
                    need_value = true;
                }
                Some(b']') => {
                    i += 1;
                    let Frame::Array(items, _) = stack.pop().ok_or(Error)? else {
                        return Err(Error);
                    };
                    value = Some(Value::Array(items));
                }
                _ => return Err(Error),
            },
            Frame::Object(_, state, key) if *state == 0 || *state == 1 => {
                if *state == 0 && bytes.get(i) == Some(&b'}') {
                    i += 1;
                    let Frame::Object(items, _, _) = stack.pop().ok_or(Error)? else {
                        return Err(Error);
                    };
                    value = Some(Value::Object(items));
                } else {
                    *key = string(bytes, &mut i)?;
                    whitespace(bytes, &mut i);
                    if bytes.get(i) != Some(&b':') {
                        return Err(Error);
                    }
                    i += 1;
                    *state = 2;
                    need_value = true;
                }
            }
            Frame::Object(_, state, _) if *state == 3 => match bytes.get(i) {
                Some(b',') => {
                    i += 1;
                    *state = 1;
                }
                Some(b'}') => {
                    i += 1;
                    let Frame::Object(items, _, _) = stack.pop().ok_or(Error)? else {
                        return Err(Error);
                    };
                    value = Some(Value::Object(items));
                }
                _ => return Err(Error),
            },
            _ => return Err(Error),
        }
    }
}

/// Match an encoding/json struct field name (Go `encoding/json/fold.go`).
pub fn field_matches(name: &str, field: &str) -> bool {
    fn fold(c: char) -> char {
        match c {
            '\u{212a}' => 'k',
            '\u{017f}' => 's',
            _ => c.to_ascii_lowercase(),
        }
    }
    name.chars().map(fold).eq(field.chars().map(fold))
}
