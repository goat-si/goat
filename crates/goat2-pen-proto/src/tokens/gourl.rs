//! A byte-level port of Go's `net/url.Parse` (and `net/netip.ParseAddr` for bracketed hosts), as built for Pen by the
//! Go toolchain that builds goat2-pen: Go 1.26.0, from `go 1.26.0` in `pen/go.mod` (`go-version-file` in release and CI),
//! so `urlstrictcolons=1`.
//!
//! Pen's relay rules (`wire.RelayOrigin`, `mesh.relayScheme`, `login.ValidTempWebOrigin`) are defined by what Go's
//! parser accepts and how it splits a URL, so they cannot use a WHATWG parser (the `url` crate or the facade's
//! `wire::relay_origin`): the two disagree on hosts with colons, percent escapes, IPv6 zones, userinfo and ports.
//! Every function here follows `$GOROOT/src/net/url/url.go` line by line; the comments name the Go function.

use crate::control::go_quote;
use thiserror::Error;

/// Go's `*url.Error` from `url.Parse`: `Error()` is `parse <%q url>: <reason>` (url.go `Error.Error`). The URL is
/// the text before `#`, or the whole text when the fragment is what failed (url.go `Parse`).
#[derive(Clone, Debug, Eq, PartialEq, Error)]
#[error("parse {}: {kind}", go_quote(.url))]
pub struct UrlError {
    /// `Error.URL`.
    pub url: Vec<u8>,
    /// `Error.Err`.
    pub kind: UrlErrorKind,
}

fn quote_byte(b: &u8) -> String {
    go_quote(std::slice::from_ref(b))
}

/// Why Go's `url.Parse` refuses a URL (`url.Error.Err`), printing Go's text.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum UrlErrorKind {
    /// url.go `parse`.
    #[error("net/url: invalid control character in URL")]
    ControlCharacter,
    /// url.go `getScheme`.
    #[error("missing protocol scheme")]
    MissingScheme,
    /// url.go `parse`.
    #[error("first path segment in URL cannot contain colon")]
    ColonInFirstSegment,
    /// url.go `parseAuthority`.
    #[error("net/url: invalid userinfo")]
    InvalidUserinfo,
    /// url.go `parseHost`: a `[` past the start, or an IPv4 address in brackets.
    #[error("invalid IP-literal")]
    InvalidIpLiteral,
    /// url.go `parseHost`.
    #[error("missing ']' in host")]
    MissingBracket,
    /// url.go `parseHost`: `invalid port %q after host` with the colon and what follows it.
    #[error("invalid port {} after host", go_quote(.0))]
    InvalidPort(Vec<u8>),
    /// url.go `parseHost`: `invalid host: %w` around `netip.ParseAddr`'s error.
    #[error("invalid host: {0}")]
    InvalidHost(AddrError),
    /// url.go `EscapeError`: the bad escape, at most 3 bytes.
    #[error("invalid URL escape {}", go_quote(.0))]
    InvalidEscape(Vec<u8>),
    /// url.go `InvalidHostError`: the one ASCII byte a host may not hold.
    #[error("invalid character {} in host name", quote_byte(.0))]
    InvalidHostCharacter(u8),
}

/// `netip.parseAddrError` (`$GOROOT/src/net/netip/netip.go`): `ParseAddr(<%q in>): <msg>`, then ` (at <%q at>)`
/// when `at` is not empty.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AddrError {
    /// The whole string given to `ParseAddr`.
    pub input: Vec<u8>,
    /// Go's explanation.
    pub msg: &'static str,
    /// The unparsed rest where the failure was found, empty when Go names none.
    pub at: Vec<u8>,
}

impl std::fmt::Display for AddrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ParseAddr({}): {}", go_quote(&self.input), self.msg)?;
        if !self.at.is_empty() {
            write!(f, " (at {})", go_quote(&self.at))?;
        }
        Ok(())
    }
}

impl std::error::Error for AddrError {}

/// Go's `url.Userinfo`: the unescaped user name and, when the userinfo held a colon, the password.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Userinfo {
    /// `Userinfo.Username()`.
    pub username: Vec<u8>,
    /// `Userinfo.Password()`, `None` when no password was set.
    pub password: Option<Vec<u8>>,
}

/// The fields of Go's `url.URL` that Pen reads, as bytes (Go strings may hold any bytes).
///
/// `RawPath` and `RawFragment` are not kept: Pen only ever asks whether `Path` is empty, and `RawPath` is empty
/// whenever `Path` is (url.go `setPath`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GoUrl {
    /// `URL.Scheme`, lowercased by `parse`.
    pub scheme: Vec<u8>,
    /// `URL.Opaque`.
    pub opaque: Vec<u8>,
    /// `URL.User`.
    pub user: Option<Userinfo>,
    /// `URL.Host` (host or host:port, unescaped).
    pub host: Vec<u8>,
    /// `URL.Path` (unescaped).
    pub path: Vec<u8>,
    /// `URL.OmitHost`.
    pub omit_host: bool,
    /// `URL.ForceQuery`.
    pub force_query: bool,
    /// `URL.RawQuery`.
    pub raw_query: Vec<u8>,
    /// `URL.Fragment` (unescaped).
    pub fragment: Vec<u8>,
}

impl GoUrl {
    /// `URL.Hostname()`: the host without its port and without IPv6 brackets.
    pub fn hostname(&self) -> &[u8] {
        split_host_port(&self.host).0
    }

    /// `URL.Port()`: the port digits, empty when the host has none.
    pub fn port(&self) -> &[u8] {
        split_host_port(&self.host).1
    }
}

// The encoding modes of url.go (gen_encoding_table.go "START encoding").
type Mode = u8;
const ENCODE_PATH: Mode = 1;
const ENCODE_PATH_SEGMENT: Mode = 1 << 1;
const ENCODE_HOST: Mode = 1 << 2;
const ENCODE_ZONE: Mode = 1 << 3;
const ENCODE_USER_PASSWORD: Mode = 1 << 4;
const ENCODE_QUERY_COMPONENT: Mode = 1 << 5;
const ENCODE_FRAGMENT: Mode = 1 << 6;

/// gen_encoding_table.go `shouldEscape`, from which Go generates url.go's `table`.
fn should_escape(c: u8, mode: Mode) -> bool {
    if c.is_ascii_alphanumeric() {
        return false;
    }
    if (mode == ENCODE_HOST || mode == ENCODE_ZONE)
        && matches!(
            c,
            b'!' | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b'='
                | b':'
                | b'['
                | b']'
                | b'<'
                | b'>'
                | b'"'
        )
    {
        return false;
    }
    match c {
        b'-' | b'_' | b'.' | b'~' => return false,
        b'$' | b'&' | b'+' | b',' | b'/' | b':' | b';' | b'=' | b'?' | b'@' => match mode {
            ENCODE_PATH => return c == b'?',
            ENCODE_PATH_SEGMENT => return matches!(c, b'/' | b';' | b',' | b'?'),
            ENCODE_USER_PASSWORD => return matches!(c, b'@' | b'/' | b'?' | b':'),
            ENCODE_QUERY_COMPONENT => return true,
            ENCODE_FRAGMENT => return false,
            _ => {}
        },
        _ => {}
    }
    if mode == ENCODE_FRAGMENT && matches!(c, b'!' | b'(' | b')' | b'*') {
        return false;
    }
    true
}

/// url.go `unhex` for a byte `ishex` accepted.
fn unhex(c: u8) -> u8 {
    9 * (c >> 6) + (c & 15)
}

/// url.go `unescape`.
fn unescape(s: &[u8], mode: Mode) -> Result<Vec<u8>, UrlErrorKind> {
    let mut escapes = 0usize;
    let mut has_plus = false;
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'%' => {
                escapes += 1;
                if i + 2 >= s.len()
                    || !s[i + 1].is_ascii_hexdigit()
                    || !s[i + 2].is_ascii_hexdigit()
                {
                    let bad = &s[i..];
                    return Err(UrlErrorKind::InvalidEscape(
                        bad[..bad.len().min(3)].to_vec(),
                    ));
                }
                let escape = &s[i..i + 3];
                if mode == ENCODE_HOST && unhex(s[i + 1]) < 8 && escape != b"%25" {
                    return Err(UrlErrorKind::InvalidEscape(escape.to_vec()));
                }
                if mode == ENCODE_ZONE {
                    let v = (unhex(s[i + 1]) << 4) | unhex(s[i + 2]);
                    if escape != b"%25" && v != b' ' && should_escape(v, ENCODE_HOST) {
                        return Err(UrlErrorKind::InvalidEscape(escape.to_vec()));
                    }
                }
                i += 3;
            }
            b'+' => {
                has_plus = mode == ENCODE_QUERY_COMPONENT;
                i += 1;
            }
            c => {
                if (mode == ENCODE_HOST || mode == ENCODE_ZONE)
                    && c < 0x80
                    && should_escape(c, mode)
                {
                    return Err(UrlErrorKind::InvalidHostCharacter(c));
                }
                i += 1;
            }
        }
    }
    if escapes == 0 && !has_plus {
        return Ok(s.to_vec());
    }
    let plus = if mode == ENCODE_QUERY_COMPONENT {
        b' '
    } else {
        b'+'
    };
    let mut out = Vec::with_capacity(s.len() - 2 * escapes);
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'%' => {
                out.push((unhex(s[i + 1]) << 4) | unhex(s[i + 2]));
                i += 2;
            }
            b'+' => out.push(plus),
            c => out.push(c),
        }
        i += 1;
    }
    Ok(out)
}

/// url.go `getScheme`: the scheme (not yet lowercased) and the rest.
fn get_scheme(raw: &[u8]) -> Result<(&[u8], &[u8]), UrlErrorKind> {
    for (i, &c) in raw.iter().enumerate() {
        if c.is_ascii_alphabetic() {
            continue;
        }
        if c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.') {
            if i == 0 {
                return Ok((b"", raw));
            }
            continue;
        }
        if c == b':' {
            if i == 0 {
                return Err(UrlErrorKind::MissingScheme);
            }
            return Ok((&raw[..i], &raw[i + 1..]));
        }
        return Ok((b"", raw));
    }
    Ok((b"", raw))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn rfind_byte(s: &[u8], b: u8) -> Option<usize> {
    s.iter().rposition(|&c| c == b)
}

fn find_byte(s: &[u8], b: u8) -> Option<usize> {
    s.iter().position(|&c| c == b)
}

/// url.go `Parse`: cuts the fragment, parses the rest, then unescapes the fragment. An error names the text before
/// `#`, or the whole text when the fragment failed, as Go's `url.Error` does.
pub fn parse(raw: &[u8]) -> Result<GoUrl, UrlError> {
    let (head, fragment) = match find_byte(raw, b'#') {
        Some(i) => (&raw[..i], &raw[i + 1..]),
        None => (raw, &b""[..]),
    };
    let mut url = parse_reference(head).map_err(|kind| UrlError {
        url: head.to_vec(),
        kind,
    })?;
    if !fragment.is_empty() {
        url.fragment = unescape(fragment, ENCODE_FRAGMENT).map_err(|kind| UrlError {
            url: raw.to_vec(),
            kind,
        })?;
    }
    Ok(url)
}

/// url.go `parse(rawURL, viaRequest=false)`.
fn parse_reference(raw: &[u8]) -> Result<GoUrl, UrlErrorKind> {
    if raw.iter().any(|&b| b < b' ' || b == 0x7f) {
        return Err(UrlErrorKind::ControlCharacter);
    }
    let mut url = GoUrl::default();
    if raw == b"*" {
        url.path = b"*".to_vec();
        return Ok(url);
    }
    let (scheme, mut rest) = get_scheme(raw)?;
    url.scheme = scheme.to_ascii_lowercase();
    if rest.last() == Some(&b'?') && rest.iter().filter(|&&c| c == b'?').count() == 1 {
        url.force_query = true;
        rest = &rest[..rest.len() - 1];
    } else if let Some(i) = find_byte(rest, b'?') {
        url.raw_query = rest[i + 1..].to_vec();
        rest = &rest[..i];
    }
    if !rest.starts_with(b"/") {
        if !url.scheme.is_empty() {
            url.opaque = rest.to_vec();
            return Ok(url);
        }
        let segment = find_byte(rest, b'/').map_or(rest, |i| &rest[..i]);
        if segment.contains(&b':') {
            return Err(UrlErrorKind::ColonInFirstSegment);
        }
    }
    if (!url.scheme.is_empty() || !rest.starts_with(b"///")) && rest.starts_with(b"//") {
        let mut authority = &rest[2..];
        rest = b"";
        if let Some(i) = find_byte(authority, b'/') {
            rest = &authority[i..];
            authority = &authority[..i];
        }
        let (user, host) = parse_authority(&url.scheme, authority)?;
        url.user = user;
        url.host = host;
    } else if !url.scheme.is_empty() && rest.starts_with(b"/") {
        url.omit_host = true;
    }
    url.path = unescape(rest, ENCODE_PATH)?;
    Ok(url)
}

/// url.go `parseAuthority`.
fn parse_authority(
    scheme: &[u8],
    authority: &[u8],
) -> Result<(Option<Userinfo>, Vec<u8>), UrlErrorKind> {
    let at = rfind_byte(authority, b'@');
    let host = parse_host(scheme, at.map_or(authority, |i| &authority[i + 1..]))?;
    let Some(at) = at else {
        return Ok((None, host));
    };
    let userinfo = &authority[..at];
    if !valid_userinfo(userinfo) {
        return Err(UrlErrorKind::InvalidUserinfo);
    }
    let user = match find_byte(userinfo, b':') {
        None => Userinfo {
            username: unescape(userinfo, ENCODE_USER_PASSWORD)?,
            password: None,
        },
        Some(i) => Userinfo {
            username: unescape(&userinfo[..i], ENCODE_USER_PASSWORD)?,
            password: Some(unescape(&userinfo[i + 1..], ENCODE_USER_PASSWORD)?),
        },
    };
    Ok((Some(user), host))
}

/// url.go `parseHost` of Go 1.26.0, the toolchain `pen/go.mod` names and release and CI build goat2-pen with
/// (`go-version-file: pen/go.mod`). Two rules differ from later Go: the last `[` starts an IP literal wherever it is,
/// and whatever comes before it is dropped (`"a[::1]"` is `[::1]`); and a second colon outside brackets makes the port
/// invalid for every scheme but `postgres` / `postgresql` (`urlstrictcolons=1`, the default for a `go 1.26` module).
/// Where Go 1.26.0 would slice past itself and panic (a `]` before the last `[`), this refuses with `missing ']'`.
fn parse_host(scheme: &[u8], host: &[u8]) -> Result<Vec<u8>, UrlErrorKind> {
    match rfind_byte(host, b'[') {
        Some(open) => {
            let close = rfind_byte(host, b']').ok_or(UrlErrorKind::MissingBracket)?;
            if close < open + 1 {
                return Err(UrlErrorKind::MissingBracket);
            }
            let colon_port = &host[close + 1..];
            if !valid_optional_port(colon_port) {
                return Err(UrlErrorKind::InvalidPort(colon_port.to_vec()));
            }
            let colon_port = unescape(colon_port, ENCODE_HOST)?;
            let hostname = &host[open + 1..close];
            let unescaped = match find(hostname, b"%25") {
                Some(zone) => {
                    let mut out = unescape(&hostname[..zone], ENCODE_HOST)?;
                    out.extend(unescape(&hostname[zone..], ENCODE_ZONE)?);
                    out
                }
                None => unescape(hostname, ENCODE_HOST)?,
            };
            match parse_addr(&unescaped) {
                Ok(GoAddr::V6 { .. }) => {}
                Ok(GoAddr::V4(_)) => return Err(UrlErrorKind::InvalidIpLiteral),
                Err(e) => return Err(UrlErrorKind::InvalidHost(e)),
            }
            let mut out = Vec::with_capacity(unescaped.len() + 2 + colon_port.len());
            out.push(b'[');
            out.extend(unescaped);
            out.push(b']');
            out.extend(colon_port);
            Ok(out)
        }
        None => {
            if let Some(first) = find_byte(host, b':') {
                let last = rfind_byte(host, b':').unwrap_or(first);
                // Go 1.26.0 with urlstrictcolons=1: the port starts at the first colon, so a second one makes it
                // invalid; only postgres URLs (a host list) split at the last colon.
                let split = if last != first && (scheme == b"postgresql" || scheme == b"postgres") {
                    last
                } else {
                    first
                };
                if !valid_optional_port(&host[split..]) {
                    return Err(UrlErrorKind::InvalidPort(host[split..].to_vec()));
                }
            }
            unescape(host, ENCODE_HOST)
        }
    }
}

/// url.go `validOptionalPort`: empty, or a colon followed by digits only.
pub fn valid_optional_port(port: &[u8]) -> bool {
    match port.split_first() {
        None => true,
        Some((b':', digits)) => digits.iter().all(u8::is_ascii_digit),
        Some(_) => false,
    }
}

/// url.go `validUserinfo`. Go walks runes, so any non-ASCII byte fails as its rune (or `RuneError`) would.
fn valid_userinfo(s: &[u8]) -> bool {
    s.iter().all(|&c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                b'-' | b'.'
                    | b'_'
                    | b':'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b'%'
                    | b'@'
            )
    })
}

/// url.go `splitHostPort`: (host without brackets, port).
pub fn split_host_port(host_port: &[u8]) -> (&[u8], &[u8]) {
    let mut host = host_port;
    let mut port: &[u8] = b"";
    if let Some(colon) = rfind_byte(host, b':')
        && valid_optional_port(&host[colon..])
    {
        port = &host[colon + 1..];
        host = &host[..colon];
    }
    if host.len() >= 2 && host.starts_with(b"[") && host.ends_with(b"]") {
        host = &host[1..host.len() - 1];
    }
    (host, port)
}

/// An address as Go's `netip.ParseAddr` returns it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GoAddr {
    /// An IPv4 address (dotted decimal, no leading zeros).
    V4([u8; 4]),
    /// An IPv6 address with its zone (empty when none).
    V6 {
        /// The 16 address bytes.
        addr: [u8; 16],
        /// The zone after `%`, as bytes.
        zone: Vec<u8>,
    },
}

/// `netip.ParseAddr` (`$GOROOT/src/net/netip/netip.go`): the first `.`, `:` or `%` picks the parser. Errors carry
/// Go's `parseAddrError` text.
pub fn parse_addr(s: &[u8]) -> Result<GoAddr, AddrError> {
    for &c in s {
        match c {
            b'.' => return parse_ipv4_fields(s, s).map(GoAddr::V4),
            b':' => return parse_ipv6(s),
            b'%' => return Err(addr_error(s, "missing IPv6 address", b"")),
            _ => {}
        }
    }
    Err(addr_error(s, "unable to parse IP", b""))
}

fn addr_error(input: &[u8], msg: &'static str, at: &[u8]) -> AddrError {
    AddrError {
        input: input.to_vec(),
        msg,
        at: at.to_vec(),
    }
}

/// netip.go `parseIPv4Fields` over `s`, a part of `input` (the whole string, which errors name).
fn parse_ipv4_fields(input: &[u8], s: &[u8]) -> Result<[u8; 4], AddrError> {
    let mut fields = [0u8; 4];
    let (mut val, mut pos, mut digits) = (0u32, 0usize, 0usize);
    for (i, &c) in s.iter().enumerate() {
        if c.is_ascii_digit() {
            if digits == 1 && val == 0 {
                return Err(addr_error(
                    input,
                    "IPv4 field has octet with leading zero",
                    b"",
                ));
            }
            val = val * 10 + u32::from(c - b'0');
            digits += 1;
            if val > 255 {
                return Err(addr_error(input, "IPv4 field has value >255", b""));
            }
        } else if c == b'.' {
            if i == 0 || i == s.len() - 1 || s[i - 1] == b'.' {
                return Err(addr_error(
                    input,
                    "IPv4 field must have at least one digit",
                    &s[i..],
                ));
            }
            if pos == 3 {
                return Err(addr_error(input, "IPv4 address too long", b""));
            }
            fields[pos] = val as u8; // reason: val <= 255, checked above
            pos += 1;
            val = 0;
            digits = 0;
        } else {
            return Err(addr_error(input, "unexpected character", &s[i..]));
        }
    }
    if pos < 3 {
        return Err(addr_error(input, "IPv4 address too short", b""));
    }
    fields[3] = val as u8; // reason: val <= 255, checked above
    Ok(fields)
}

/// netip.go `parseIPv6`.
fn parse_ipv6(input: &[u8]) -> Result<GoAddr, AddrError> {
    let err = |msg: &'static str, at: &[u8]| addr_error(input, msg, at);
    let (mut s, zone) = match find_byte(input, b'%') {
        Some(i) if i + 1 == input.len() => {
            return Err(err("zone must be a non-empty string", b""));
        }
        Some(i) => (&input[..i], &input[i + 1..]),
        None => (input, &b""[..]),
    };
    let mut ip = [0u8; 16];
    let mut ellipsis: Option<usize> = None;
    if s.starts_with(b"::") {
        ellipsis = Some(0);
        s = &s[2..];
        if s.is_empty() {
            return Ok(GoAddr::V6 {
                addr: ip,
                zone: zone.to_vec(),
            });
        }
    }
    let mut i = 0usize;
    while i < 16 {
        let mut off = 0usize;
        let mut acc = 0u32;
        while off < s.len() {
            let Some(d) = (s[off] as char).to_digit(16) else {
                break;
            };
            acc = (acc << 4) + d;
            if off > 3 {
                return Err(err("each group must have 4 or less digits", s));
            }
            if acc > 0xffff {
                return Err(err("IPv6 field has value >=2^16", s));
            }
            off += 1;
        }
        if off == 0 {
            return Err(err(
                "each colon-separated field must have at least one digit",
                s,
            ));
        }
        if off < s.len() && s[off] == b'.' {
            if ellipsis.is_none() && i != 12 {
                return Err(err(
                    "embedded IPv4 address must replace the final 2 fields of the address",
                    s,
                ));
            }
            if i + 4 > 16 {
                return Err(err(
                    "too many hex fields to fit an embedded IPv4 at the end of the address",
                    s,
                ));
            }
            ip[i..i + 4].copy_from_slice(&parse_ipv4_fields(input, s)?);
            s = b"";
            i += 4;
            break;
        }
        ip[i] = (acc >> 8) as u8; // reason: acc <= 0xffff
        ip[i + 1] = acc as u8; // reason: low byte of acc
        i += 2;
        s = &s[off..];
        if s.is_empty() {
            break;
        }
        if s[0] != b':' {
            return Err(err("unexpected character, want colon", s));
        }
        if s.len() == 1 {
            return Err(err("colon must be followed by more characters", s));
        }
        s = &s[1..];
        if s[0] == b':' {
            if ellipsis.is_some() {
                return Err(err("multiple :: in address", s));
            }
            ellipsis = Some(i);
            s = &s[1..];
            if s.is_empty() {
                break;
            }
        }
    }
    if !s.is_empty() {
        return Err(err("trailing garbage after address", s));
    }
    if i < 16 {
        let Some(e) = ellipsis else {
            return Err(err("address string too short", b""));
        };
        let n = 16 - i;
        for j in (e..i).rev() {
            ip[j + n] = ip[j];
        }
        ip[e..e + n].fill(0);
    } else if ellipsis.is_some() {
        return Err(err(
            "the :: must expand to at least one field of zeros",
            b"",
        ));
    }
    Ok(GoAddr::V6 {
        addr: ip,
        zone: zone.to_vec(),
    })
}

/// `net.ParseIP(s).IsLoopback()` (`$GOROOT/src/net/ip.go`): a zone fails `ParseIP`; IPv4 and IPv4-mapped IPv6 in
/// 127.0.0.0/8 and `::1` are loopback.
pub fn is_loopback_ip(s: &[u8]) -> bool {
    match parse_addr(s) {
        Ok(GoAddr::V4(v4)) => v4[0] == 127,
        Ok(GoAddr::V6 { addr, zone }) if zone.is_empty() => {
            if addr[..10].iter().all(|&b| b == 0) && addr[10] == 0xff && addr[11] == 0xff {
                addr[12] == 127
            } else {
                addr == std::net::Ipv6Addr::LOCALHOST.octets()
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_ports_and_zones() {
        let u = parse(b"wss://User:p%40ss@[fe80::1%25en0]:443/x?q#f").unwrap();
        assert_eq!(u.scheme, b"wss");
        assert_eq!(u.host, b"[fe80::1%en0]:443");
        assert_eq!(u.hostname(), b"fe80::1%en0");
        assert_eq!(u.port(), b"443");
        assert_eq!(
            u.user,
            Some(Userinfo {
                username: b"User".to_vec(),
                password: Some(b"p@ss".to_vec())
            })
        );
        assert_eq!(
            (
                u.path.as_slice(),
                u.raw_query.as_slice(),
                u.fragment.as_slice()
            ),
            (&b"/x"[..], &b"q"[..], &b"f"[..])
        );
        let refusal = |raw: &[u8]| parse(raw).map(|_| ()).map_err(|e| e.to_string());
        // Go 1.26.0 urlstrictcolons: every scheme but postgres refuses a second colon.
        assert_eq!(
            refusal(b"https://a:b:443"),
            Err(r#"parse "https://a:b:443": invalid port ":b:443" after host"#.into())
        );
        assert_eq!(
            refusal(b"wss://a:b:443"),
            Err(r#"parse "wss://a:b:443": invalid port ":b:443" after host"#.into())
        );
        assert_eq!(parse(b"postgres://a:b:5432").unwrap().hostname(), b"a:b");
        // Go 1.26.0 takes the last '[' wherever it is and drops what comes before it.
        assert_eq!(parse(b"wss://a[::1]:443").unwrap().host, b"[::1]:443");
        assert_eq!(
            refusal(b"wss://]x["),
            Err(r#"parse "wss://]x[": missing ']' in host"#.into())
        );
        assert_eq!(
            refusal(b"https://[1.2.3.4]"),
            Err(r#"parse "https://[1.2.3.4]": invalid IP-literal"#.into())
        );
        assert_eq!(
            refusal(b"https://a%41"),
            Err(r#"parse "https://a%41": invalid URL escape "%41""#.into())
        );
        assert_eq!(
            refusal(b"https://a%e2%8"),
            Err(r#"parse "https://a%e2%8": invalid URL escape "%8""#.into())
        );
        assert_eq!(
            refusal(b"https://a#%\xe2\x82\xac"),
            Err(r#"parse "https://a#%€": invalid URL escape "%\xe2\x82""#.into())
        );
        assert_eq!(
            refusal(b"https://a b"),
            Err(r#"parse "https://a b": invalid character " " in host name"#.into())
        );
        assert_eq!(
            refusal(b"https://[1::2::3]"),
            Err(
                r#"parse "https://[1::2::3]": invalid host: ParseAddr("1::2::3"): multiple :: in address (at ":3")"#
                    .into()
            )
        );
        assert_eq!(parse(b"https://a%c3%a9").unwrap().host, "aé".as_bytes());
        assert_eq!(
            refusal(b"https://a\n#x"),
            Err(r#"parse "https://a\n": net/url: invalid control character in URL"#.into())
        );
        // The control-character check runs before the fragment is cut off, on the head only.
        assert_eq!(parse(b"https://a#\n").unwrap().fragment, b"\n");
        assert!(parse(b"https:host").unwrap().opaque == b"host");
    }

    #[test]
    fn netip_and_loopback() {
        let refusal = |s: &[u8]| parse_addr(s).map_err(|e| e.to_string()).err();
        assert_eq!(parse_addr(b"1.2.3.4"), Ok(GoAddr::V4([1, 2, 3, 4])));
        assert_eq!(
            refusal(b"01.2.3.4").as_deref(),
            Some(r#"ParseAddr("01.2.3.4"): IPv4 field has octet with leading zero"#)
        );
        assert_eq!(
            parse_addr(b"::ffff:1.2.3.4").map(|a| matches!(a, GoAddr::V6 { .. })),
            Ok(true)
        );
        assert_eq!(
            refusal(b"1::2::3").as_deref(),
            Some(r#"ParseAddr("1::2::3"): multiple :: in address (at ":3")"#)
        );
        assert_eq!(
            refusal(b"fe80::1%").as_deref(),
            Some(r#"ParseAddr("fe80::1%"): zone must be a non-empty string"#)
        );
        assert_eq!(
            refusal(b"::1.2..3").as_deref(),
            Some(r#"ParseAddr("::1.2..3"): IPv4 field must have at least one digit (at ".3")"#)
        );
        assert!(is_loopback_ip(b"127.9.9.9"));
        assert!(is_loopback_ip(b"::ffff:127.0.0.1"));
        assert!(is_loopback_ip(b"0:0::1"));
        assert!(!is_loopback_ip(b"::1%lo0"));
        assert!(!is_loopback_ip(b"::2"));
    }
}
