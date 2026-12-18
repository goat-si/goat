//! Go's `encoding/json` and `encoding/base64` as the relay's policy and accounting types need them, over
//! [`goat2_pen_proto::strictjson`].
//!
//! Decoding walks an object's members in order and hands each one, raw, to the field it reaches by Go's rules (an exact
//! name first, else a case-folded one, [`strictjson::fold_eq`]): members apply in order, so the last one wins and a
//! repeated object member merges into the earlier one; `null` leaves a plain field as it was and clears a pointer or
//! slice; an unknown member is ignored (or refused, for `DisallowUnknownFields`). A `time.Time` field gets the raw
//! bytes, as Go's `UnmarshalJSON` does, so an escape inside a time string is refused as in Go. Every failure is one
//! error: callers map it to their own message, as Go's callers do.
//!
//! Encoding builds [`Value`]s in Go's field order (callers leave out `omitempty` members) and writes them with
//! [`strictjson::encode`]; floats use [`go_float`], Go's `float64` encoder.

use goat2_pen_proto::strictjson::{self, Value};

use super::gotime::GoTime;

/// A JSON document Go would refuse to decode into the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeError;

pub type Decoded<T> = Result<T, DecodeError>;

fn ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

fn skip_string(b: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < b.len() {
        match b[i] {
            b'"' => return i + 1,
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    i
}

/// The end of the (already validated) value starting at `i`.
fn skip_value(b: &[u8], i: usize) -> usize {
    match b.get(i) {
        Some(b'"') => skip_string(b, i),
        Some(b'{' | b'[') => {
            let mut depth = 0usize;
            let mut j = i;
            while j < b.len() {
                match b[j] {
                    b'"' => {
                        j = skip_string(b, j);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return j + 1;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            j
        }
        _ => {
            let mut j = i;
            while j < b.len() && !matches!(b[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
            {
                j += 1;
            }
            j
        }
    }
}

/// A raw JSON value already checked by [`strictjson::parse`].
#[derive(Clone, Copy, Debug)]
pub struct Raw<'a>(&'a [u8]);

impl<'a> Raw<'a> {
    /// Validates a whole document as `json.Unmarshal` does before decoding (`checkValid`).
    pub fn document(b: &'a [u8]) -> Decoded<Raw<'a>> {
        strictjson::parse(b).map_err(|_| DecodeError)?;
        let start = ws(b, 0);
        let end = skip_value(b, start);
        Ok(Raw(&b[start..end]))
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.0
    }

    pub fn is_null(&self) -> bool {
        self.0 == b"null"
    }

    fn value(&self) -> Decoded<Value> {
        strictjson::parse(self.0).map_err(|_| DecodeError)
    }

    /// The members of an object in order, names decoded; `None` when the value is not an object.
    pub fn members(&self) -> Option<Vec<(String, Raw<'a>)>> {
        let b = self.0;
        if b.first() != Some(&b'{') {
            return None;
        }
        let mut out = Vec::new();
        let mut i = ws(b, 1);
        if b.get(i) == Some(&b'}') {
            return Some(out);
        }
        loop {
            let kend = skip_string(b, i);
            let name = match &strictjson::parse(&b[i..kend]) {
                Ok(Value::String(s)) => s.clone(),
                _ => return None,
            };
            i = ws(b, kend);
            i = ws(b, i + 1); // the colon
            let vend = skip_value(b, i);
            out.push((name, Raw(&b[i..vend])));
            i = ws(b, vend);
            match b.get(i) {
                Some(b',') => i = ws(b, i + 1),
                _ => return Some(out),
            }
        }
    }
}

/// Go's field matching for a struct with the JSON names `names`: the index a member name reaches, if any.
pub fn field(names: &[&str], key: &str) -> Option<usize> {
    names
        .iter()
        .position(|n| *n == key)
        .or_else(|| names.iter().position(|n| strictjson::fold_eq(key, n)))
}

/// Decodes an object into `dst` as `json.Unmarshal` does: `null` leaves it as it was, a non-object is a type error,
/// each member goes to `set(dst, field index, raw value)`. With `strict` (`DisallowUnknownFields`) a member that
/// reaches no field is an error.
pub fn decode_struct<T>(
    raw: Raw<'_>,
    names: &[&str],
    strict: bool,
    dst: &mut T,
    mut set: impl FnMut(&mut T, usize, Raw<'_>) -> Decoded<()>,
) -> Decoded<()> {
    if raw.is_null() {
        return Ok(());
    }
    let members = raw.members().ok_or(DecodeError)?;
    for (k, v) in members {
        match field(names, &k) {
            Some(i) => set(dst, i, v)?,
            None if strict => return Err(DecodeError),
            None => {}
        }
    }
    Ok(())
}

/// A `string` field.
pub fn set_string(dst: &mut String, raw: Raw<'_>) -> Decoded<()> {
    match &raw.value()? {
        Value::Null => {}
        Value::String(s) => dst.clone_from(s),
        _ => return Err(DecodeError),
    }
    Ok(())
}

/// A `bool` field.
pub fn set_bool(dst: &mut bool, raw: Raw<'_>) -> Decoded<()> {
    match &raw.value()? {
        Value::Null => {}
        Value::Bool(b) => *dst = *b,
        _ => return Err(DecodeError),
    }
    Ok(())
}

/// A `*bool` field.
pub fn set_opt_bool(dst: &mut Option<bool>, raw: Raw<'_>) -> Decoded<()> {
    match &raw.value()? {
        Value::Null => *dst = None,
        Value::Bool(b) => *dst = Some(*b),
        _ => return Err(DecodeError),
    }
    Ok(())
}

/// An `int64` field (`strconv.ParseInt`: no fraction, no exponent, in range).
pub fn set_i64(dst: &mut i64, raw: Raw<'_>) -> Decoded<()> {
    let v = raw.value()?;
    if v != Value::Null {
        *dst = v.as_i64().ok_or(DecodeError)?;
    }
    Ok(())
}

/// An `*int64` field.
pub fn set_opt_i64(dst: &mut Option<i64>, raw: Raw<'_>) -> Decoded<()> {
    let v = raw.value()?;
    *dst = match &v {
        Value::Null => None,
        v => Some(v.as_i64().ok_or(DecodeError)?),
    };
    Ok(())
}

/// A `uint64` field (`strconv.ParseUint`: no sign).
pub fn set_u64(dst: &mut u64, raw: Raw<'_>) -> Decoded<()> {
    let v = raw.value()?;
    if v != Value::Null {
        *dst = v.as_u64().ok_or(DecodeError)?;
    }
    Ok(())
}

/// An `int` field holding a small count (the meter state's `"v"`).
pub fn set_int(dst: &mut i64, raw: Raw<'_>) -> Decoded<()> {
    set_i64(dst, raw)
}

/// A `float64` field (`strconv.ParseFloat`: a value out of range is an error).
pub fn set_f64(dst: &mut f64, raw: Raw<'_>) -> Decoded<()> {
    match &raw.value()? {
        Value::Null => {}
        Value::Number(n) => {
            let f: f64 = n.parse().map_err(|_| DecodeError)?;
            if f.is_infinite() {
                return Err(DecodeError);
            }
            *dst = f;
        }
        _ => return Err(DecodeError),
    }
    Ok(())
}

/// A `[]string` field: `None` is Go's nil slice. A repeated member decodes into the slice the earlier one left, so a
/// `null` element keeps the earlier element at its index (as [`strictjson::Fields::strings`]).
pub fn set_strings(dst: &mut Option<Vec<String>>, raw: Raw<'_>) -> Decoded<()> {
    match &raw.value()? {
        Value::Null => *dst = None,
        Value::Array(items) => {
            let prev = dst.take().unwrap_or_default();
            let mut list = Vec::with_capacity(items.len());
            for (i, it) in items.iter().enumerate() {
                match it {
                    Value::Null => list.push(prev.get(i).cloned().unwrap_or_default()),
                    Value::String(s) => list.push(s.clone()),
                    _ => return Err(DecodeError),
                }
            }
            *dst = Some(list);
        }
        _ => return Err(DecodeError),
    }
    Ok(())
}

/// A `time.Time` field: `time.Time.UnmarshalJSON` on the raw bytes (`null` leaves it, anything but a quoted strict
/// RFC 3339 text is an error).
pub fn set_time(dst: &mut GoTime, raw: Raw<'_>) -> Decoded<()> {
    let b = raw.bytes();
    if b == b"null" {
        return Ok(());
    }
    if b.len() < 2 || b[0] != b'"' || b[b.len() - 1] != b'"' {
        return Err(DecodeError);
    }
    *dst = GoTime::parse_rfc3339(&b[1..b.len() - 1]).ok_or(DecodeError)?;
    Ok(())
}

/// Go's `float64` JSON encoding (`encoding/json` `floatEncoder`): the shortest decimal, in exponent form below
/// 1e-6 and from 1e21 up, with `e-07` written `e-7`. `None` for NaN and infinities, which Go refuses.
pub fn go_float(f: f64) -> Option<String> {
    if !f.is_finite() {
        return None;
    }
    let abs = f.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        let s = format!("{f:e}");
        let (mant, exp) = s.split_once('e')?;
        return Some(match exp.strip_prefix('-') {
            Some(neg) => format!("{mant}e-{neg}"),
            None => format!("{mant}e+{exp:0>2}"),
        });
    }
    Some(format!("{f}"))
}

/// A float64 [`Value`] (callers only pass finite values; a non-finite one is written as 0).
pub fn float(f: f64) -> Value {
    Value::Number(go_float(f).unwrap_or_else(|| "0".into()))
}

/// A `time.Time` [`Value`]; `None` where Go's `MarshalJSON` fails.
pub fn time(t: GoTime) -> Option<Value> {
    t.format_rfc3339_nano().map(Value::String)
}

/// `json.Marshal`.
pub fn marshal(v: &Value) -> Vec<u8> {
    strictjson::encode(v)
}

/// `json.NewEncoder(w).Encode(v)`: the value and a newline.
pub fn encode_line(v: &Value) -> Vec<u8> {
    let mut b = strictjson::encode(v);
    b.push(b'\n');
    b
}

const URL_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// `base64.RawURLEncoding.EncodeToString`.
pub fn b64url_encode(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &c)| n | (u32::from(c) << (16 - 8 * i)));
        let take = chunk.len() + 1;
        for k in 0..take {
            out.push(char::from(
                URL_ALPHABET[((n >> (18 - 6 * k)) & 63) as usize],
            ));
        }
    }
    out
}

/// `base64.RawURLEncoding.DecodeString`: CR and LF are skipped, `=` and other bytes outside the alphabet are refused,
/// one dangling character is refused, and non-zero trailing bits are accepted (Go's decoder is not strict).
pub fn b64url_decode(s: impl AsRef<[u8]>) -> Option<Vec<u8>> {
    let s = s.as_ref();
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut n = 0;
    for &c in s {
        if c == b'\r' || c == b'\n' {
            continue;
        }
        let d = URL_ALPHABET.iter().position(|&a| a == c)? as u32;
        acc = (acc << 6) | d;
        n += 1;
        if n == 4 {
            out.extend_from_slice(&acc.to_be_bytes()[1..4]);
            acc = 0;
            n = 0;
        }
    }
    match n {
        0 => {}
        2 => out.push((acc >> 4) as u8),
        3 => {
            out.push((acc >> 10) as u8);
            out.push((acc >> 2) as u8);
        }
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_print_as_go() {
        let cases: &[(f64, &str)] = &[
            (33_554_432.0, "33554432"),
            (0.5, "0.5"),
            (1e21, "1e+21"),
            (1.5e-7, "1.5e-7"),
            (1e-10, "1e-10"),
            (123_456.789, "123456.789"),
            (0.0, "0"),
            (-0.0, "-0"),
            (1e-6, "0.000001"),
            (1.2345e300, "1.2345e+300"),
        ];
        for (f, want) in cases {
            assert_eq!(go_float(*f).as_deref(), Some(*want), "{f}");
        }
        assert_eq!(go_float(f64::NAN), None);
    }

    #[test]
    fn raw_url_base64_is_go_lenient() {
        assert_eq!(b64url_decode("AQID").unwrap(), [1, 2, 3]);
        assert_eq!(b64url_decode("AQ\nID").unwrap(), [1, 2, 3]);
        assert_eq!(b64url_decode("AR").unwrap(), [1]); // trailing bits set
        assert_eq!(b64url_decode("AQ=="), None);
        assert_eq!(b64url_decode("A"), None);
        assert_eq!(b64url_decode("A+"), None);
        assert_eq!(b64url_encode(&[0xfb, 0xff]), "-_8");
        assert_eq!(b64url_decode(b64url_encode(b"hello")).unwrap(), b"hello");
    }

    #[test]
    fn members_keep_order_duplicates_and_raw_values() {
        let doc = br#" {"a" : "x\u0041", "A":[1,{"b":"}"}], "c":null} "#;
        let raw = Raw::document(doc).unwrap();
        let m = raw.members().unwrap();
        let names: Vec<&str> = m.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["a", "A", "c"]);
        assert_eq!(m[0].1.bytes(), br#""x\u0041""#);
        assert_eq!(m[1].1.bytes(), br#"[1,{"b":"}"}]"#);
        assert!(m[2].1.is_null());
        assert_eq!(field(&["a"], "A"), Some(0));
        let mut t = GoTime::ZERO;
        assert!(set_time(&mut t, Raw(br#""1970-01-01T00:00:0\u0030Z""#)).is_err());
        assert!(set_time(&mut t, Raw(br#""1970-01-01T00:00:01Z""#)).is_ok());
        assert_eq!(t.unix_secs(), 1);
    }
}
