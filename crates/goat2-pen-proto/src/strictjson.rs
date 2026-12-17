//! Go-exact JSON for the Pen host: the reader and writer Go's `encoding/json` would be, plus Go's strict checks for
//! signed bodies.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/strictjson/strictjson.go`, and the `encoding/json` behaviour the
//! Pen state files and signed records depend on (Go 1.26 runs the v1 engine; Go 1.27 runs v1 on the v2 engine with the
//! same results for everything here).
//!
//! Reading ([`parse`]) keeps every object member in order, duplicates included, so a typed decoder ([`Fields`]) applies
//! Go's rules: a member reaches a field by exact name first, else by case folding ([`fold_eq`]); members apply in order,
//! so the last one wins; `null` leaves a plain field as it was and clears a pointer, slice or map field; a field with its
//! own decoder (`json.RawMessage`, a type with `UnmarshalJSON`) sees the `null` itself. Strings decode as Go does: a lone
//! surrogate escape and each byte of an invalid UTF-8 sequence become U+FFFD. Numbers keep their literal text, so an
//! integer field takes them with Go's `strconv.ParseInt`/`ParseUint` rules ([`Value::as_i64`], [`Value::as_u64`]).
//!
//! Writing ([`encode`], [`encode_indent`]) is `json.Marshal` and `json.MarshalIndent(v, "", "  ")`: `<`, `>`, `&`,
//! U+2028 and U+2029 escaped, `\b \f \n \r \t` short, other control bytes as `\u00xx`; the caller builds objects in Go's
//! field order and leaves out `omitempty` members itself.

use std::fmt;

/// A parsed JSON value. Objects keep their members in input order, duplicates included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    /// The number's literal text, as written (always valid JSON number syntax).
    Number(String),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

/// A JSON syntax, type or strictness error. The text names the problem; Go's exact wording is not reproduced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn err<T>(msg: impl Into<String>) -> Result<T, Error> {
    Err(Error(msg.into()))
}

/// Parses one JSON value that must fill `input` (surrounding whitespace allowed), as `json.Unmarshal` validates it.
pub fn parse(input: &[u8]) -> Result<Value, Error> {
    let mut p = Parser { b: input, i: 0 };
    p.ws();
    let v = p.value(0)?;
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
    let v = p.value(0)?;
    p.ws();
    let more = p.i < p.b.len() && p.b[p.i] != b']' && p.b[p.i] != b'}';
    Ok((v, more))
}

/// Go's decoder refuses nesting deeper than 10000.
const MAX_DEPTH: usize = 10_000;

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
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

    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        if depth > MAX_DEPTH {
            return err("exceeded max depth");
        }
        match self.peek() {
            None => err("unexpected end of JSON input"),
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b't') => self.lit(b"true", Value::Bool(true)),
            Some(b'f') => self.lit(b"false", Value::Bool(false)),
            Some(b'n') => self.lit(b"null", Value::Null),
            Some(c) if c == b'-' || c.is_ascii_digit() => self.number(),
            Some(_) => err("invalid character looking for beginning of value"),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, Error> {
        self.i += 1;
        let mut members = Vec::new();
        self.ws();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Value::Object(members));
        }
        loop {
            self.ws();
            if self.peek() != Some(b'"') {
                return err("invalid character looking for beginning of object key string");
            }
            let k = self.string()?;
            self.ws();
            if self.peek() != Some(b':') {
                return err("invalid character after object key");
            }
            self.i += 1;
            self.ws();
            let v = self.value(depth + 1)?;
            members.push((k, v));
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Value::Object(members));
                }
                _ => return err("invalid character after object key:value pair"),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, Error> {
        self.i += 1;
        let mut items = Vec::new();
        self.ws();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.ws();
            items.push(self.value(depth + 1)?);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Value::Array(items));
                }
                _ => return err("invalid character after array element"),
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

    /// A string literal, unquoted as Go's `unquote` does.
    fn string(&mut self) -> Result<String, Error> {
        self.i += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return err("unexpected end of JSON input in string");
            };
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(out);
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
    let Value::Object(members) = v else {
        return err("not an object");
    };
    let mut out: Vec<String> = Vec::with_capacity(members.len());
    for (k, _) in members {
        if out.contains(&k) {
            return err(format!("duplicate member {k:?}"));
        }
        out.push(k);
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

// ---- typed decoding in Go's order ---------------------------------------------------------------------------

/// An object's members grouped by the struct field they reach under Go's matching: an exact name first, else a folded
/// one. Members that reach no field are dropped (Go ignores them).
pub struct Fields<'a> {
    names: &'a [&'a str],
    hits: Vec<Vec<&'a Value>>,
}

impl<'a> Fields<'a> {
    /// Groups `v`'s members for `names`; `v` must be an object (else Go's type error).
    pub fn of(v: &'a Value, names: &'a [&'a str]) -> Result<Self, Error> {
        let Value::Object(members) = v else {
            return err("cannot unmarshal non-object into struct");
        };
        let mut hits: Vec<Vec<&Value>> = vec![Vec::new(); names.len()];
        for (k, val) in members {
            let idx = names
                .iter()
                .position(|n| n == k)
                .or_else(|| names.iter().position(|n| fold_eq(k, n)));
            if let Some(i) = idx {
                hits[i].push(val);
            }
        }
        Ok(Self { names, hits })
    }

    fn get(&self, name: &str) -> &[&'a Value] {
        match self.names.iter().position(|n| *n == name) {
            Some(i) => &self.hits[i],
            None => &[],
        }
    }

    /// Whether any member reached field `name`.
    pub fn present(&self, name: &str) -> bool {
        !self.get(name).is_empty()
    }

    /// Every member that reached `name`, in order, for a field with its own decoder: Go calls it for each in turn.
    pub fn each(&self, name: &str) -> Vec<&'a Value> {
        self.get(name).to_vec()
    }

    /// A `string` field.
    pub fn string(&self, name: &str) -> Result<String, Error> {
        let mut out = String::new();
        for v in self.get(name) {
            match v {
                Value::Null => {}
                Value::String(s) => out.clone_from(s),
                _ => return err(format!("cannot unmarshal into string field {name}")),
            }
        }
        Ok(out)
    }

    /// A `*string` field.
    pub fn opt_string(&self, name: &str) -> Result<Option<String>, Error> {
        let mut out = None;
        for v in self.get(name) {
            match v {
                Value::Null => out = None,
                Value::String(s) => out = Some(s.clone()),
                _ => return err(format!("cannot unmarshal into string field {name}")),
            }
        }
        Ok(out)
    }

    /// A `bool` field.
    pub fn bool(&self, name: &str) -> Result<bool, Error> {
        let mut out = false;
        for v in self.get(name) {
            match v {
                Value::Null => {}
                Value::Bool(b) => out = *b,
                _ => return err(format!("cannot unmarshal into bool field {name}")),
            }
        }
        Ok(out)
    }

    /// A `*bool` field.
    pub fn opt_bool(&self, name: &str) -> Result<Option<bool>, Error> {
        let mut out = None;
        for v in self.get(name) {
            match v {
                Value::Null => out = None,
                Value::Bool(b) => out = Some(*b),
                _ => return err(format!("cannot unmarshal into bool field {name}")),
            }
        }
        Ok(out)
    }

    /// An `int`/`int64` field.
    pub fn i64(&self, name: &str) -> Result<i64, Error> {
        let mut out = 0;
        for v in self.get(name) {
            if **v != Value::Null {
                out = v
                    .as_i64()
                    .ok_or_else(|| Error(format!("cannot unmarshal into int field {name}")))?;
            }
        }
        Ok(out)
    }

    /// A `*int64` field.
    pub fn opt_i64(&self, name: &str) -> Result<Option<i64>, Error> {
        let mut out = None;
        for v in self.get(name) {
            out = match v {
                Value::Null => None,
                v => Some(
                    v.as_i64()
                        .ok_or_else(|| Error(format!("cannot unmarshal into int field {name}")))?,
                ),
            };
        }
        Ok(out)
    }

    /// A `uint64` field.
    pub fn u64(&self, name: &str) -> Result<u64, Error> {
        let mut out = 0;
        for v in self.get(name) {
            if **v != Value::Null {
                out = v
                    .as_u64()
                    .ok_or_else(|| Error(format!("cannot unmarshal into uint field {name}")))?;
            }
        }
        Ok(out)
    }

    /// A `*uint64` field.
    pub fn opt_u64(&self, name: &str) -> Result<Option<u64>, Error> {
        let mut out = None;
        for v in self.get(name) {
            out = match v {
                Value::Null => None,
                v => Some(
                    v.as_u64()
                        .ok_or_else(|| Error(format!("cannot unmarshal into uint field {name}")))?,
                ),
            };
        }
        Ok(out)
    }

    /// A `[]string` field: `None` is Go's nil slice (absent or `null`), `Some(vec![])` an empty one.
    pub fn strings(&self, name: &str) -> Result<Option<Vec<String>>, Error> {
        let mut out = None;
        for v in self.get(name) {
            out = match v {
                Value::Null => None,
                Value::Array(items) => {
                    let mut list = Vec::with_capacity(items.len());
                    for it in items {
                        match it {
                            Value::Null => list.push(String::new()),
                            Value::String(s) => list.push(s.clone()),
                            _ => {
                                return err(format!("cannot unmarshal into []string field {name}"));
                            }
                        }
                    }
                    Some(list)
                }
                _ => return err(format!("cannot unmarshal into []string field {name}")),
            };
        }
        Ok(out)
    }

    /// A `[]byte` field: padded standard base64 as `encoding/json` reads it (trailing bits accepted, no newlines).
    pub fn bytes(&self, name: &str) -> Result<Option<Vec<u8>>, Error> {
        let mut out = None;
        for v in self.get(name) {
            out = match v {
                Value::Null => None,
                Value::String(s) => Some(
                    std_b64_decode(s)
                        .ok_or_else(|| Error(format!("illegal base64 data in {name}")))?,
                ),
                _ => return err(format!("cannot unmarshal into []byte field {name}")),
            };
        }
        Ok(out)
    }

    /// A slice field of elements with their own decoder (`[]T`): `None` is nil; `elem` decodes one element (a `null`
    /// element included, which Go leaves as the zero value or hands to the element's `UnmarshalJSON`).
    pub fn list<T>(
        &self,
        name: &str,
        elem: impl Fn(&Value) -> Result<T, Error>,
    ) -> Result<Option<Vec<T>>, Error> {
        let mut out = None;
        for v in self.get(name) {
            out = match v {
                Value::Null => None,
                Value::Array(items) => {
                    Some(items.iter().map(&elem).collect::<Result<Vec<T>, Error>>()?)
                }
                _ => return err(format!("cannot unmarshal into slice field {name}")),
            };
        }
        Ok(out)
    }

    /// A `map[string]V` field: `None` is a nil map; objects merge into the map (Go keeps earlier keys), and `null`
    /// clears it. `elem` decodes one value (`null` included, which Go stores as the zero value).
    #[allow(clippy::type_complexity)] // reason: Go's ordered map of decoded values, used by two codecs only
    pub fn map<V>(
        &self,
        name: &str,
        elem: impl Fn(&Value) -> Result<V, Error>,
    ) -> Result<Option<Vec<(String, V)>>, Error> {
        let mut out: Option<Vec<(String, V)>> = None;
        for v in self.get(name) {
            match v {
                Value::Null => out = None,
                Value::Object(members) => {
                    let m = out.get_or_insert_with(Vec::new);
                    for (k, ev) in members {
                        let ev = elem(ev)?;
                        match m.iter_mut().find(|(mk, _)| mk == k) {
                            Some(slot) => slot.1 = ev,
                            None => m.push((k.clone(), ev)),
                        }
                    }
                }
                _ => return err(format!("cannot unmarshal into map field {name}")),
            }
        }
        Ok(out)
    }
}

impl Value {
    /// Go's decode of this value into an `int`/`int64`: an integer literal (`strconv.ParseInt`, no fraction or
    /// exponent) in range; anything else is a type error.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Number(s) => s.parse::<i64>().ok(),
            _ => None,
        }
    }

    /// Go's decode of this value into a `uint64` (`strconv.ParseUint`: no sign, so `-0` is refused).
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Number(s) if !s.starts_with('-') => s.parse::<u64>().ok(),
            _ => None,
        }
    }

    /// An integer value.
    pub fn int(n: impl fmt::Display) -> Value {
        Value::Number(n.to_string())
    }

    /// A string value.
    pub fn str(s: impl Into<String>) -> Value {
        Value::String(s.into())
    }

    /// A `[]string` value: `None` (nil) is `null`.
    pub fn strings(list: Option<&[String]>) -> Value {
        match list {
            None => Value::Null,
            Some(l) => Value::Array(l.iter().map(|s| Value::String(s.clone())).collect()),
        }
    }

    /// A `[]byte` value: `None` (nil) is `null`, else padded standard base64.
    pub fn bytes(b: Option<&[u8]>) -> Value {
        match b {
            None => Value::Null,
            Some(b) => Value::String(std_b64_encode(b)),
        }
    }

    /// A Go map with string keys: members sorted by key bytes, as `json.Marshal` writes maps.
    pub fn map(mut members: Vec<(String, Value)>) -> Value {
        members.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        Value::Object(members)
    }
}

// ---- encoding/json's []byte base64 (StdEncoding with padding) ----------------------------------------------------

const STD_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `base64.StdEncoding.EncodeToString`.
pub fn std_b64_encode(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &c)| n | (u32::from(c) << (16 - 8 * i)));
        let idx = |shift: u32| char::from(STD_ALPHABET[((n >> shift) & 63) as usize]);
        out.push(idx(18));
        out.push(idx(12));
        out.push(if chunk.len() > 1 { idx(6) } else { '=' });
        out.push(if chunk.len() > 2 { idx(0) } else { '=' });
    }
    out
}

/// `encoding/json`'s decode of a `[]byte`: padded standard base64; non-zero trailing bits accepted, no newlines.
pub fn std_b64_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(4) {
        return None;
    }
    let groups = b.len() / 4;
    let mut out = Vec::with_capacity(groups * 3);
    for (gi, chunk) in b.chunks(4).enumerate() {
        let pads = chunk.iter().rev().take_while(|&&c| c == b'=').count();
        if pads > 2 || (pads > 0 && gi + 1 != groups) {
            return None;
        }
        let mut n = 0u32;
        for &c in &chunk[..4 - pads] {
            let d = STD_ALPHABET.iter().position(|&a| a == c)?;
            n = (n << 6) | d as u32;
        }
        n <<= 6 * pads;
        let bytes = n.to_be_bytes();
        out.extend_from_slice(&bytes[1..4 - pads]);
    }
    Some(out)
}

// ---- writing --------------------------------------------------------------------------------------------------

/// `json.Marshal`'s bytes for `v`.
pub fn encode(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(&mut out, v, false, 0);
    out
}

/// `json.MarshalIndent(v, "", "  ")`'s bytes for `v` (no final newline; Go's `WriteJSON` adds one).
pub fn encode_indent(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(&mut out, v, true, 0);
    out
}

fn newline(out: &mut Vec<u8>, indent: bool, depth: usize) {
    if indent {
        out.push(b'\n');
        for _ in 0..depth {
            out.extend_from_slice(b"  ");
        }
    }
}

fn write_value(out: &mut Vec<u8>, v: &Value, indent: bool, depth: usize) {
    match v {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(n) => out.extend_from_slice(n.as_bytes()),
        Value::String(s) => write_string(out, s),
        Value::Array(items) => {
            out.push(b'[');
            if !items.is_empty() {
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    newline(out, indent, depth + 1);
                    write_value(out, it, indent, depth + 1);
                }
                newline(out, indent, depth);
            }
            out.push(b']');
        }
        Value::Object(members) => {
            out.push(b'{');
            if !members.is_empty() {
                for (i, (k, it)) in members.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    newline(out, indent, depth + 1);
                    write_string(out, k);
                    out.push(b':');
                    if indent {
                        out.push(b' ');
                    }
                    write_value(out, it, indent, depth + 1);
                }
                newline(out, indent, depth);
            }
            out.push(b'}');
        }
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// A Go string literal with `encoding/json`'s escaping (HTML-safe).
pub fn write_string(out: &mut Vec<u8>, s: &str) {
    out.push(b'"');
    for c in s.chars() {
        match c {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\u{8}' => out.extend_from_slice(b"\\b"),
            '\u{c}' => out.extend_from_slice(b"\\f"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\t' => out.extend_from_slice(b"\\t"),
            c if (c as u32) < 0x20 || c == '<' || c == '>' || c == '&' => {
                let n = c as u32 as usize;
                out.extend_from_slice(b"\\u00");
                out.push(HEX[n >> 4]);
                out.push(HEX[n & 15]);
            }
            '\u{2028}' => out.extend_from_slice(b"\\u2028"),
            '\u{2029}' => out.extend_from_slice(b"\\u2029"),
            c => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    out.push(b'"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_decode_as_go() {
        let v = parse(b"\"a\\ud800b\\udc00\\ud83d\\ude00\xffz\"").expect("parse");
        assert_eq!(
            v,
            Value::String("a\u{FFFD}b\u{FFFD}\u{1F600}\u{FFFD}z".into())
        );
        assert!(parse(b"\"a\x01\"").is_err());
        // A truncated 3-byte sequence is one U+FFFD per byte, as utf8.DecodeRune reads it.
        assert_eq!(
            parse(b"\"\xe2\x82a\"").expect("parse"),
            Value::String("\u{FFFD}\u{FFFD}a".into())
        );
    }

    #[test]
    fn writes_as_go() {
        let s = Value::String("\u{8}\u{c}\n<>&\u{2028}\u{2029}\u{1}\u{7f}é".into());
        assert_eq!(
            encode(&s),
            "\"\\b\\f\\n\\u003c\\u003e\\u0026\\u2028\\u2029\\u0001\u{7f}é\"".as_bytes()
        );
        let v = Value::Object(vec![
            ("a".into(), Value::Array(vec![])),
            ("b".into(), Value::Object(vec![])),
            (
                "c".into(),
                Value::Array(vec![
                    Value::int(1),
                    Value::Object(vec![("d".into(), Value::Null)]),
                ]),
            ),
        ]);
        assert_eq!(
            String::from_utf8(encode_indent(&v)).expect("utf8"),
            "{\n  \"a\": [],\n  \"b\": {},\n  \"c\": [\n    1,\n    {\n      \"d\": null\n    }\n  ]\n}"
        );
    }

    #[test]
    fn keys_follow_the_decoder() {
        assert!(keys(br#"{"a":1,"a":2}"#).is_err());
        assert_eq!(
            keys(br#"{"a":1}}"#).expect("Go's decoder stops at the first value"),
            vec!["a".to_owned()]
        );
        assert!(keys(br#"{"a":1}x"#).is_err());
        assert!(keys(b"[1]").is_err());
    }

    #[test]
    fn folding_matches_go() {
        assert!(fold_eq("INVITER", "inviter"));
        assert!(fold_eq("\u{17F}ignPub", "signPub"));
        assert!(fold_eq("\u{212A}eys", "keys"));
        assert!(!fold_eq("\u{131}nviter", "inviter"));
        assert!(!fold_eq("sign_pub", "signPub"));
        let v =
            parse(br#"{"Inviter":"x","inviter":"y","INVITER":"z","n":1,"n":null}"#).expect("parse");
        let f = Fields::of(&v, &["inviter", "n"]).expect("object");
        assert_eq!(f.string("inviter").expect("string"), "z");
        assert_eq!(f.i64("n").expect("int"), 1);
    }

    #[test]
    fn numbers_follow_strconv() {
        assert_eq!(Value::Number("-0".into()).as_i64(), Some(0));
        assert_eq!(Value::Number("-0".into()).as_u64(), None);
        assert_eq!(Value::Number("1.0".into()).as_i64(), None);
        assert_eq!(Value::Number("1e2".into()).as_i64(), None);
        assert_eq!(Value::Number("9223372036854775808".into()).as_i64(), None);
        assert!(parse(b"01").is_err());
    }

    #[test]
    fn std_base64_as_encoding_json() {
        assert_eq!(std_b64_encode(&[1, 2, 3, 250]), "AQID+g==");
        assert_eq!(std_b64_decode("AQID+g=="), Some(vec![1, 2, 3, 250]));
        assert_eq!(std_b64_decode("AQID+h=="), Some(vec![1, 2, 3, 250]));
        assert_eq!(std_b64_decode("AQID+g"), None);
        assert_eq!(std_b64_decode("AQID-g=="), None);
        assert_eq!(std_b64_decode(""), Some(vec![]));
    }
}
