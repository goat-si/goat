//! The small, strict part of HTTP/1 the egress proxy reads. What it does not accept exactly, it refuses:
//! a head another server could read differently would let one request hide a second one.

use super::rules::{Target, parse_authority};

/// Most bytes a request head may have, the empty line included.
pub const MAX_HEAD_BYTES: usize = 16 * 1024;
const MAX_HEADERS: usize = 128;

/// A parsed request head.
#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    pub method: String,
    pub target: String,
    require_host: bool,
    headers: Vec<(String, Vec<u8>)>,
}

/// What the client wants.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// A tunnel to this host.
    Connect(Target),
    /// One plain request: where to, the head to send there, and how many body bytes follow.
    Forward {
        target: Target,
        head: Vec<u8>,
        body: u64,
    },
}

/// Where the head ends in "bytes", its empty line included.
pub fn head_end(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| at + 4)
}

fn is_token(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b))
}

/// Read a complete head. None for every deviation: a bare CR or LF, a NUL, a folded line, a space before a
/// colon, an unknown version.
pub fn parse_head(bytes: &[u8]) -> Option<Head> {
    let text = bytes.strip_suffix(b"\r\n\r\n")?;
    let mut lines = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.windows(2).position(|w| w == b"\r\n") {
        lines.push(&rest[..at]);
        rest = &rest[at + 2..];
    }
    lines.push(rest);
    let clean = |line: &[u8]| {
        line.iter()
            .all(|b| *b == b'\t' || (*b >= 0x20 && *b != 0x7f))
    };
    if lines.len() > MAX_HEADERS + 1 || !lines.iter().all(|line| clean(line)) {
        return None;
    }
    let first = std::str::from_utf8(lines.first()?).ok()?;
    let mut words = first.split(' ');
    let (method, target, version) = (words.next()?, words.next()?, words.next()?);
    if words.next().is_some()
        || !is_token(method.as_bytes())
        || target.is_empty()
        || !target.bytes().all(|b| b.is_ascii_graphic())
        || !matches!(version, "HTTP/1.1" | "HTTP/1.0")
    {
        return None;
    }
    let mut headers = Vec::with_capacity(lines.len());
    for line in &lines[1..] {
        let colon = line.iter().position(|b| *b == b':')?;
        let name = &line[..colon];
        if !is_token(name) {
            return None;
        }
        headers.push((
            String::from_utf8_lossy(name).to_ascii_lowercase(),
            line[colon + 1..].trim_ascii().to_vec(),
        ));
    }
    Some(Head {
        require_host: version == "HTTP/1.1",
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
    })
}

/// Headers that belong to one connection and never travel on.
const HOP_BY_HOP: &[&str] = &[
    "host",
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authorization",
    "proxy-authenticate",
    "te",
    "trailer",
    "content-length",
];

impl Head {
    fn values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a [u8]> {
        self.headers
            .iter()
            .filter(move |(header, _)| header == name)
            .map(|(_, value)| value.as_slice())
    }

    /// The one credential sent for this proxy, without its scheme.
    pub fn basic_credential(&self) -> Option<&[u8]> {
        let mut values = self.values("proxy-authorization");
        let value = values.next().filter(|_| values.next().is_none())?;
        let (scheme, credential) = value.split_at_checked(6)?;
        scheme
            .eq_ignore_ascii_case(b"basic ")
            .then(|| credential.trim_ascii())
    }

    fn check_host(&self, target: &Target, default: u16) -> Option<()> {
        let mut values = self.values("host");
        let Some(value) = values.next() else {
            return (!self.require_host).then_some(());
        };
        let host = parse_authority(std::str::from_utf8(value).ok()?, Some(default))?;
        (host == *target && values.next().is_none()).then_some(())
    }

    /// Plain HTTP within a CONNECT stream retains the connection's authority.
    pub(super) fn tunnel_body(mut self, expected: &Target) -> Option<u64> {
        self.require_host = true;
        if self.method.eq_ignore_ascii_case("CONNECT")
            || self.values("proxy-authorization").next().is_some()
        {
            return None;
        }
        if self.target.starts_with('/') && !self.target.starts_with("//") {
            self.target = format!("http://{expected}{}", self.target);
        }
        match self.into_request()? {
            Request::Forward { target, body, .. } if &target == expected => Some(body),
            _ => None,
        }
    }

    /// Turn the head into what the proxy does with it. None is a bad request.
    pub fn into_request(self) -> Option<Request> {
        if self.method == "CONNECT" {
            let target = parse_authority(&self.target, None)?;
            self.check_host(&target, target.port)?;
            if self.values("content-length").next().is_some()
                || self.values("transfer-encoding").next().is_some()
            {
                return None;
            }
            return Some(Request::Connect(target));
        }
        let url = self.target.as_str();
        if !url.get(..7)?.eq_ignore_ascii_case("http://") || url.contains('#') {
            return None;
        }
        let rest = &url[7..];
        let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        let target = parse_authority(authority, Some(80))?;
        self.check_host(&target, 80)?;
        // A body length only one reading exists for, and no protocol change.
        if self.values("transfer-encoding").next().is_some()
            || self.values("upgrade").next().is_some()
        {
            return None;
        }
        let mut lengths = self.values("content-length");
        let body = match (lengths.next(), lengths.next()) {
            (None, _) => None,
            (Some(value), None) if !value.is_empty() && value.iter().all(u8::is_ascii_digit) => {
                Some(std::str::from_utf8(value).ok()?.parse::<u64>().ok()?)
            }
            _ => return None,
        };
        let mut dropped: Vec<String> = Vec::new();
        for value in self.values("connection") {
            for name in value.split(|b| *b == b',') {
                dropped.push(String::from_utf8_lossy(name.trim_ascii()).to_ascii_lowercase());
            }
        }
        let slash = if path.starts_with('/') { "" } else { "/" };
        let mut host = target.to_string();
        if target.port == 80 {
            host.truncate(host.len() - ":80".len());
        }
        let mut head =
            format!("{} {slash}{path} HTTP/1.1\r\nHost: {host}\r\n", self.method).into_bytes();
        for (name, value) in &self.headers {
            if HOP_BY_HOP.contains(&name.as_str()) || dropped.contains(name) {
                continue;
            }
            head.extend_from_slice(name.as_bytes());
            head.extend_from_slice(b": ");
            head.extend_from_slice(value);
            head.extend_from_slice(b"\r\n");
        }
        if let Some(length) = body {
            head.extend_from_slice(format!("content-length: {length}\r\n").as_bytes());
        }
        head.extend_from_slice(b"connection: close\r\n\r\n");
        Some(Request::Forward {
            target,
            head,
            body: body.unwrap_or(0),
        })
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
