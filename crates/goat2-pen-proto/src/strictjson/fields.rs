//! Typed decoding in Go's order, and `encoding/json`'s `[]byte` base64.

use zeroize::{Zeroize as _, Zeroizing};

use super::*;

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

    /// A `string` field, wiping previous values on duplicate fields or later type errors.
    pub fn string_zeroizing(&self, name: &str) -> Result<Zeroizing<String>, Error> {
        let mut out = Zeroizing::new(String::new());
        for v in self.get(name) {
            match v {
                Value::Null => {}
                Value::String(s) => {
                    out.zeroize();
                    out.reserve_exact(s.len());
                    out.push_str(s);
                }
                _ => return err(format!("cannot unmarshal into string field {name}")),
            }
        }
        Ok(out)
    }

    /// A `string` field.
    pub fn string(&self, name: &str) -> Result<String, Error> {
        self.string_zeroizing(name)
            .map(|mut z| std::mem::take(&mut *z))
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

    /// A §[]string§ field: §None§ is Go's nil slice (absent or §null§), §Some(vec![])§ an empty one. A repeated
    /// member decodes into the slice the earlier one left, so a §null§ element keeps the earlier element at its index
    /// (Go also reuses spare capacity past the earlier length; that is not modelled).
    pub fn strings(&self, name: &str) -> Result<Option<Vec<String>>, Error> {
        let mut out: Option<Vec<String>> = None;
        for v in self.get(name) {
            out = match v {
                Value::Null => None,
                Value::Array(items) => {
                    let prev = out.take().unwrap_or_default();
                    let mut list = Vec::with_capacity(items.len());
                    for (i, it) in items.iter().enumerate() {
                        match it {
                            Value::Null => list.push(prev.get(i).cloned().unwrap_or_default()),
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

    /// A `[]byte` field into zeroizing storage: wipes previous values on duplicate fields and partial output on error.
    pub fn bytes_zeroizing(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        let mut out: Option<Zeroizing<Vec<u8>>> = None;
        for v in self.get(name) {
            match v {
                Value::Null => {
                    out = None;
                }
                Value::String(s) => {
                    let decoded = std_b64_decode_zeroizing(s)
                        .ok_or_else(|| Error(format!("illegal base64 data in {name}")))?;
                    out = Some(decoded);
                }
                Value::Array(items) => {
                    let prev = out.take();
                    let mut list = Zeroizing::new(Vec::with_capacity(items.len()));
                    for (i, it) in items.iter().enumerate() {
                        match it {
                            Value::Null => {
                                list.push(
                                    prev.as_deref().and_then(|p| p.get(i).copied()).unwrap_or(0),
                                );
                            }
                            it => list.push(
                                it.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or_else(
                                    || Error(format!("cannot unmarshal into []byte field {name}")),
                                )?,
                            ),
                        }
                    }
                    out = Some(list);
                }
                _ => return err(format!("cannot unmarshal into []byte field {name}")),
            }
        }
        Ok(out)
    }

    /// A §[]byte§ field: padded standard base64 as §encoding/json§ reads it (CR and LF skipped, trailing bits
    /// accepted), or a JSON array of numbers 0 to 255 (a §null§ element keeps the earlier byte at its index).
    pub fn bytes(&self, name: &str) -> Result<Option<Vec<u8>>, Error> {
        self.bytes_zeroizing(name)
            .map(|opt| opt.map(|mut z| std::mem::take(&mut *z)))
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

/// `encoding/json`'s decode of a `[]byte` into preallocated zeroizing storage; non-zero trailing bits accepted, CR/LF skipped.
pub fn std_b64_decode_zeroizing(s: &str) -> Option<Zeroizing<Vec<u8>>> {
    let mut b = Zeroizing::new(Vec::with_capacity(s.len()));
    b.extend(s.bytes().filter(|&c| c != b'\r' && c != b'\n'));
    if !b.len().is_multiple_of(4) {
        return None;
    }
    let groups = b.len() / 4;
    let mut out = Zeroizing::new(Vec::with_capacity(groups * 3));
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

/// `encoding/json`'s decode of a `[]byte`: padded standard base64; non-zero trailing bits accepted, no newlines.
pub fn std_b64_decode(s: &str) -> Option<Vec<u8>> {
    std_b64_decode_zeroizing(s).map(|mut z| std::mem::take(&mut *z))
}
