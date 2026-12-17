//! The `addrs` stream answers (`{v,addrs,relays?}`, at most 1,024 bytes and 16 canonical addresses).
//!
//! Owner: lane P1-E (discovery). Ports: `pen/internal/directaddrs/directaddrs.go`.
//!
//! After an authenticated kind 0x01 handshake from a key the node's goat2 registration lists, the node answers with its
//! direct candidates in one record and closes (contract "Direct listener", "Direct addresses", v1.5). Both ends use
//! this module so the record means the same on both sides, and both match Go byte for byte: the encoder writes the
//! JSON line `encoding/json` writes (HTML-safe escaping included) and the decoder accepts and refuses exactly what
//! `json.Unmarshal` into Go's `answer` struct does (case-insensitive member names, the last duplicate wins, `null`
//! leaves a number unchanged and clears the list). The corpus in `tests/vectors/discovery-directaddrs.json` is
//! written by Go (`pen/conformance-vectors/host/discovery_test.go`) and checked by `tests/discovery_vectors.rs`.

mod gojson;

pub(crate) use gojson::{go_to_lower, lossy};

use std::net::{IpAddr, SocketAddr};

use gojson::Value;

/// The handshake payload's stream value that asks for the node's direct candidates (`directaddrs.go:15`).
pub const STREAM: &str = "addrs";

/// The most candidates one answer carries (`directaddrs.go:18`).
pub const MAX_ADDRS: usize = 16;

/// The bound of an answer's plaintext, its LF included (`directaddrs.go:21`).
pub const MAX_RECORD: usize = 1024;

/// Why an answer could not be encoded or was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// More candidates than `MAX_ADDRS`.
    #[error("directaddrs: {0} addresses, at most {MAX_ADDRS}")]
    TooMany(usize),
    /// A candidate to encode that is not canonical `ip:port`.
    #[error("directaddrs: address {0:?} is not canonical ip:port")]
    NotCanonical(String),
    /// The record (with its LF) is longer than `MAX_RECORD`.
    #[error("directaddrs: answer over the record bound")]
    OverBound,
    /// Anything but one JSON line ending in LF.
    #[error("directaddrs: answer is not one line")]
    NotOneLine,
    /// The line is not JSON, or a member has the wrong JSON type.
    #[error("directaddrs: answer: {0}")]
    Json(String),
    /// `v` other than 1.
    #[error("directaddrs: answer version {0}")]
    Version(i64),
    /// `addrs` is missing or `null`: malformed, not empty.
    #[error("directaddrs: answer has no addrs list")]
    NoAddrs,
    /// A received candidate that is not canonical, or a duplicate.
    #[error("directaddrs: bad address {0:?}")]
    BadAddr(String),
}

/// Reports a candidate in canonical form: an IP literal without zone (IPv6 in brackets, no IPv4-mapped IPv6) and a
/// port 1 to 65535, written exactly as Go's `netip.AddrPort.String` renders it (`directaddrs.go:37`).
pub fn valid_addr(s: &str) -> bool {
    let Ok(ap) = s.parse::<SocketAddr>() else {
        return false;
    };
    if ap.port() == 0 {
        return false;
    }
    if let SocketAddr::V6(v6) = ap {
        // Go has no flow info and keeps zones as text; std parses neither from these strings, but refuse both anyway.
        if v6.scope_id() != 0 || v6.flowinfo() != 0 || v6.ip().to_ipv4_mapped().is_some() {
            return false;
        }
    }
    canonical(ap) == s
}

/// The candidate as Go's `netip.AddrPortFrom(ip, port).String()` writes it.
pub fn canonical(ap: SocketAddr) -> String {
    match ap.ip() {
        IpAddr::V4(ip) => format!("{ip}:{}", ap.port()),
        IpAddr::V6(ip) => format!("[{ip}]:{}", ap.port()),
    }
}

/// Renders the answer record: one JSON line with every address canonical, at most `MAX_ADDRS` of them.
pub fn encode<A: AsRef<str>>(addrs: &[A]) -> Result<Vec<u8>, Error> {
    encode_with_relays::<A, &str>(addrs, &[])
}

/// Like `encode`, with the optional relay list; trailing relays are dropped until the whole line fits the bound
/// older receivers keep (`directaddrs.go:52`).
pub fn encode_with_relays<A: AsRef<str>, R: AsRef<str>>(
    addrs: &[A],
    relays: &[R],
) -> Result<Vec<u8>, Error> {
    if addrs.len() > MAX_ADDRS {
        return Err(Error::TooMany(addrs.len()));
    }
    for a in addrs {
        if !valid_addr(a.as_ref()) {
            return Err(Error::NotCanonical(a.as_ref().to_owned()));
        }
    }
    let mut relays = relays;
    let mut line = marshal(addrs, relays);
    while line.len() + 1 > MAX_RECORD && !relays.is_empty() {
        relays = &relays[..relays.len() - 1];
        line = marshal(addrs, relays);
    }
    line.push(b'\n');
    if line.len() > MAX_RECORD {
        return Err(Error::OverBound);
    }
    Ok(line)
}

/// `json.Marshal(answer{V: 1, Addrs: addrs, Relays: relays})`, with `omitempty` on relays.
fn marshal<A: AsRef<str>, R: AsRef<str>>(addrs: &[A], relays: &[R]) -> Vec<u8> {
    let mut out = br#"{"v":1,"addrs":["#.to_vec();
    for (i, a) in addrs.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        gojson::append_string(&mut out, a.as_ref());
    }
    out.push(b']');
    if !relays.is_empty() {
        out.extend_from_slice(br#","relays":["#);
        for (i, r) in relays.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            gojson::append_string(&mut out, r.as_ref());
        }
        out.push(b']');
    }
    out.push(b'}');
    out
}

/// Reads an answer record. It refuses a record over `MAX_RECORD`, anything but one JSON line ending in LF, `v` other
/// than 1, more than `MAX_ADDRS` addresses, a duplicate, or an address that is not canonical: the whole answer is
/// then unusable, never partly taken (`directaddrs.go:96`).
pub fn decode(rec: &[u8]) -> Result<Vec<String>, Error> {
    if rec.len() > MAX_RECORD {
        return Err(Error::OverBound);
    }
    if rec.last() != Some(&b'\n') || rec[..rec.len() - 1].contains(&b'\n') {
        return Err(Error::NotOneLine);
    }
    let value = gojson::parse(rec).map_err(Error::Json)?;
    let (v, addrs) = incoming(&value)?;
    if v != 1 {
        return Err(Error::Version(v));
    }
    let addrs = addrs.ok_or(Error::NoAddrs)?;
    if addrs.len() > MAX_ADDRS {
        return Err(Error::TooMany(addrs.len()));
    }
    let mut seen = std::collections::HashSet::new();
    for s in &addrs {
        if !valid_addr(s) || !seen.insert(s.as_str()) {
            return Err(Error::BadAddr(s.clone()));
        }
    }
    Ok(addrs)
}

/// Like `decode`, and also returns the optional relay list. A malformed relay member is ignored (`None`), never an
/// error, so old and new answers both decode; `Some(vec![])` is an explicit empty list (`directaddrs.go:80`).
pub fn decode_with_relays(rec: &[u8]) -> Result<(Vec<String>, Option<Vec<String>>), Error> {
    let addrs = decode(rec)?;
    // decode parsed the same bytes, so this parse cannot fail.
    let value = gojson::parse(rec).map_err(Error::Json)?;
    let mut raw: Option<&Value> = None;
    if let Value::Object(members) = &value {
        for (key, v) in members {
            if gojson::key_matches(key, "relays") {
                raw = Some(v);
            }
        }
    }
    let relays = raw.and_then(string_list);
    Ok((addrs, relays))
}

/// Go's `json.Unmarshal(rec, &incoming{})`: members in order, the last duplicate wins, a type error fails the decode.
fn incoming(value: &Value) -> Result<(i64, Option<Vec<String>>), Error> {
    let Value::Object(members) = value else {
        return match value {
            // Unmarshal of null into a struct is a no-op: v stays 0.
            Value::Null => Ok((0, None)),
            other => Err(Error::Json(format!(
                "cannot unmarshal {} into the answer",
                other.kind()
            ))),
        };
    };
    let mut v = 0i64;
    let mut addrs: Option<GoSlice> = None;
    let mut type_error: Option<String> = None;
    for (key, val) in members {
        if gojson::key_matches(key, "v") {
            match val {
                Value::Null => {}
                Value::Number(raw) => match raw.parse::<i64>() {
                    Ok(n) if is_plain_integer(raw) => v = n,
                    _ => {
                        type_error
                            .get_or_insert_with(|| format!("cannot unmarshal number {raw} into v"));
                    }
                },
                other => {
                    type_error
                        .get_or_insert_with(|| format!("cannot unmarshal {} into v", other.kind()));
                }
            }
        } else if gojson::key_matches(key, "addrs") {
            match val {
                Value::Null => addrs = None,
                Value::Array(items) => addrs
                    .get_or_insert_with(GoSlice::default)
                    .decode(items, &mut type_error),
                other => {
                    type_error.get_or_insert_with(|| {
                        format!("cannot unmarshal {} into addrs", other.kind())
                    });
                }
            }
        }
    }
    match type_error {
        Some(e) => Err(Error::Json(e)),
        None => Ok((v, addrs.map(|s| s.to_vec()))),
    }
}

/// A Go `[]string` as `encoding/json` reuses it when the same member is decoded twice (`decode.go` `array`): a
/// backing array (its length is the capacity) and a length. A later array overwrites in place; a `null` element (or
/// one of the wrong type) keeps what the backing array held at that index, also past the old length; growth doubles
/// the capacity as `reflect.Value.Grow` does for 16-byte strings (1, 2, 4, ... 512; a 1,024-byte record holds fewer
/// than 342 elements) and copies only the visible elements; an empty array makes a fresh empty slice.
#[derive(Debug, Default)]
struct GoSlice {
    backing: Vec<String>,
    len: usize,
}

impl GoSlice {
    fn decode(&mut self, items: &[Value], type_error: &mut Option<String>) {
        for (i, item) in items.iter().enumerate() {
            if i >= self.backing.len() {
                let cap = if self.backing.is_empty() {
                    1
                } else {
                    self.backing.len() * 2
                };
                let mut grown = vec![String::new(); cap];
                grown[..self.len].clone_from_slice(&self.backing[..self.len]);
                self.backing = grown;
            }
            self.len = self.len.max(i + 1);
            match item {
                Value::String(s) => self.backing[i] = s.clone(),
                Value::Null => {}
                other => {
                    type_error.get_or_insert_with(|| {
                        format!("cannot unmarshal {} into addrs", other.kind())
                    });
                }
            }
        }
        if items.len() < self.len {
            self.len = items.len();
        }
        if items.is_empty() {
            *self = GoSlice::default();
        }
    }

    fn to_vec(&self) -> Vec<String> {
        self.backing[..self.len].to_vec()
    }
}

/// `strconv.ParseInt(raw, 10, 64)` accepts only an optional minus and digits (JSON already forbids a plus).
fn is_plain_integer(raw: &str) -> bool {
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Go's `json.Unmarshal(raw, &[]string{})`: `null` and any type error give nil, null elements are "".
fn string_list(value: &Value) -> Option<Vec<String>> {
    let Value::Array(items) = value else {
        return None;
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::String(s) => out.push(s.clone()),
            Value::Null => out.push(String::new()),
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_then_decode_round_trips() {
        let rec = encode_with_relays(
            &["10.0.0.2:7000", "[fd00::2]:7000"],
            &["wss://r.example/v1"],
        )
        .unwrap();
        assert_eq!(
            rec,
            b"{\"v\":1,\"addrs\":[\"10.0.0.2:7000\",\"[fd00::2]:7000\"],\"relays\":[\"wss://r.example/v1\"]}\n"
        );
        let (addrs, relays) = decode_with_relays(&rec).unwrap();
        assert_eq!(addrs, vec!["10.0.0.2:7000", "[fd00::2]:7000"]);
        assert_eq!(relays, Some(vec!["wss://r.example/v1".to_owned()]));
    }

    #[test]
    fn valid_addr_is_netip_canonical() {
        for ok in [
            "1.2.3.4:1",
            "[::1]:65535",
            "[fe80::1]:80",
            "[2001:db8::]:443",
        ] {
            assert!(valid_addr(ok), "{ok}");
        }
        for bad in [
            "1.2.3.4:0",
            "1.2.3.4:080",
            "[::ffff:1.2.3.4]:80",
            "[fe80::1%eth0]:80",
            "[2001:DB8::]:443",
            "[2001:db8:0:0:0:0:0:1]:443",
            "1.2.3.4",
            "01.2.3.4:80",
            "[::1.2.3.4]:80",
        ] {
            assert!(!valid_addr(bad), "{bad}");
        }
    }

    #[test]
    fn decode_follows_go_member_rules() {
        assert_eq!(
            decode(b"{\"V\":1,\"ADDRS\":[]}\n").unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            decode("{\"v\":1,\"addr\u{17f}\":[]}\n".as_bytes()).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            decode(b"{\"v\":1,\"addrs\":[],\"addrs\":null}\n"),
            Err(Error::NoAddrs)
        );
        assert_eq!(
            decode(b"{\"v\":1,\"v\":null,\"addrs\":[]}\n").unwrap(),
            Vec::<String>::new()
        );
        assert!(matches!(
            decode(b"{\"v\":1.0,\"addrs\":[]}\n"),
            Err(Error::Json(_))
        ));
        assert!(matches!(decode(b"null\n"), Err(Error::Version(0))));
        // The second array reuses the first's backing array: a null keeps the old element, even past the new length.
        let reuse = b"{\"v\":1,\"addrs\":[\"1.2.3.4:5\",\"1.2.3.4:6\"],\"addrs\":[\"1.2.3.4:7\"],\"addrs\":[null,null]}\n";
        assert_eq!(decode(reuse).unwrap(), vec!["1.2.3.4:7", "1.2.3.4:6"]);
        assert_eq!(
            decode(b"{\"v\":1,\"addrs\":[\"1.2.3.4:5\"],\"addrs\":[],\"addrs\":[null]}\n"),
            Err(Error::BadAddr(String::new()))
        );
    }
}
