//! The part of Go's `net/url.Parse` (Go 1.26 rules, `urlstrictcolons=1`) that the mesh record checks read: scheme,
//! opaque, user info, host, path, query and fragment. Login service URLs and owner avatars are judged by these fields,
//! so they must come out as Go's parser gives them.

use super::super::strictjson::fold_eq;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct GoUrl {
    pub scheme: String,
    pub opaque: String,
    pub user: bool,
    pub host: String,
    pub path: String,
    pub raw_query: String,
    pub fragment: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Host,
    Zone,
    Other,
}

fn is_hex(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

fn unhex(c: u8) -> u8 {
    char::from(c).to_digit(16).map_or(0, |d| d as u8)
}

/// Bytes a host may hold unescaped (`shouldEscape(c, encodeHost)` is false).
fn host_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!$&'()*+,;=:[]<>\"-_.~".contains(&c)
}

/// Go's `unescape` for the modes the checks need (path, fragment and user info only refuse bad escapes).
fn unescape(s: &[u8], mode: Mode) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match s[i] {
            b'%' => {
                if i + 2 >= s.len() || !is_hex(s[i + 1]) || !is_hex(s[i + 2]) {
                    return None;
                }
                let v = (unhex(s[i + 1]) << 4) | unhex(s[i + 2]);
                let is25 = &s[i..i + 3] == b"%25";
                if mode == Mode::Host && unhex(s[i + 1]) < 8 && !is25 {
                    return None;
                }
                if mode == Mode::Zone && !is25 && v != b' ' && !host_byte(v) {
                    return None;
                }
                out.push(v);
                i += 3;
            }
            c => {
                if (mode == Mode::Host || mode == Mode::Zone) && c < 0x80 && !host_byte(c) {
                    return None;
                }
                out.push(c);
                i += 1;
            }
        }
    }
    Some(out)
}

fn valid_optional_port(p: &[u8]) -> bool {
    p.is_empty() || (p[0] == b':' && p[1..].iter().all(u8::is_ascii_digit))
}

fn valid_userinfo(s: &str) -> bool {
    s.chars()
        .all(|r| r.is_ascii_alphanumeric() || "-._:~!$&'()*+,;=%@".contains(r))
}

/// `netip.ParseAddr`: `Some(true)` for an IPv4 address, `Some(false)` for IPv6 (zone allowed), `None` when invalid.
fn netip_is4(s: &str) -> Option<bool> {
    if s.parse::<std::net::Ipv4Addr>().is_ok() && !s.contains('%') {
        return Some(true);
    }
    let (addr, zone) = match s.split_once('%') {
        Some((a, z)) => (a, Some(z)),
        None => (s, None),
    };
    if zone == Some("") || !addr.contains(':') {
        return None;
    }
    addr.parse::<std::net::Ipv6Addr>().ok().map(|_| false)
}

fn parse_host(scheme: &str, host: &[u8]) -> Option<Vec<u8>> {
    let open = host.iter().rposition(|&c| c == b'[');
    match open {
        Some(i) if i > 0 => None,
        Some(_) => {
            let close = host.iter().rposition(|&c| c == b']')?;
            let colon_port = &host[close + 1..];
            if !valid_optional_port(colon_port) {
                return None;
            }
            let port = unescape(colon_port, Mode::Host)?;
            let hostname = host.get(1..close)?;
            let unescaped = match find(hostname, b"%25") {
                Some(z) => {
                    let mut h = unescape(&hostname[..z], Mode::Host)?;
                    h.extend(unescape(&hostname[z..], Mode::Zone)?);
                    h
                }
                None => unescape(hostname, Mode::Host)?,
            };
            let text = std::str::from_utf8(&unescaped).ok()?;
            if netip_is4(text)? {
                return None;
            }
            let mut out = vec![b'['];
            out.extend_from_slice(&unescaped);
            out.push(b']');
            out.extend(port);
            Some(out)
        }
        None => {
            if let Some(first) = host.iter().position(|&c| c == b':') {
                let last = host.iter().rposition(|&c| c == b':').unwrap_or(first);
                let i = if last != first && scheme != "http" && scheme != "https" {
                    last
                } else {
                    first
                };
                if !valid_optional_port(&host[i..]) {
                    return None;
                }
            }
            unescape(host, Mode::Host)
        }
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn get_scheme(raw: &str) -> Result<(&str, &str), ()> {
    for (i, c) in raw.bytes().enumerate() {
        match c {
            b'a'..=b'z' | b'A'..=b'Z' => {}
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                if i == 0 {
                    return Ok(("", raw));
                }
            }
            b':' => {
                if i == 0 {
                    return Err(());
                }
                return Ok((&raw[..i], &raw[i + 1..]));
            }
            _ => return Ok(("", raw)),
        }
    }
    Ok(("", raw))
}

fn lossy(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// `url.Parse(raw)`; `None` where Go returns an error.
pub(crate) fn parse(raw: &str) -> Option<GoUrl> {
    let (u, frag) = raw.split_once('#').unwrap_or((raw, ""));
    let mut url = GoUrl::default();
    if u.bytes().any(|b| b < b' ' || b == 0x7f) {
        return None;
    }
    if u == "*" {
        url.path = "*".into();
    } else {
        let (scheme, rest) = get_scheme(u).ok()?;
        url.scheme = scheme.to_ascii_lowercase();
        let mut rest = rest;
        if rest.ends_with('?') && rest.matches('?').count() == 1 {
            rest = &rest[..rest.len() - 1];
        } else if let Some((r, q)) = rest.split_once('?') {
            rest = r;
            url.raw_query = q.into();
        }
        let mut opaque_done = false;
        if !rest.starts_with('/') {
            if !url.scheme.is_empty() {
                url.opaque = rest.into();
                opaque_done = true;
            } else if rest.split('/').next().is_some_and(|seg| seg.contains(':')) {
                return None;
            }
        }
        if !opaque_done {
            let mut path = rest;
            if (!url.scheme.is_empty() || !rest.starts_with("///")) && rest.starts_with("//") {
                let auth_rest = &rest[2..];
                let (authority, p) = match auth_rest.find('/') {
                    Some(i) => (&auth_rest[..i], &auth_rest[i..]),
                    None => (auth_rest, ""),
                };
                path = p;
                let at = authority.rfind('@');
                let host_part = at.map_or(authority, |i| &authority[i + 1..]);
                url.host = lossy(parse_host(&url.scheme, host_part.as_bytes())?);
                if let Some(i) = at {
                    let info = &authority[..i];
                    if !valid_userinfo(info) {
                        return None;
                    }
                    let (name, pass) = info.split_once(':').unwrap_or((info, ""));
                    unescape(name.as_bytes(), Mode::Other)?;
                    unescape(pass.as_bytes(), Mode::Other)?;
                    url.user = true;
                }
            }
            url.path = lossy(unescape(path.as_bytes(), Mode::Other)?);
        }
    }
    if !frag.is_empty() {
        url.fragment = lossy(unescape(frag.as_bytes(), Mode::Other)?);
    }
    Some(url)
}

impl GoUrl {
    /// `URL.Hostname`: the host without its port and brackets.
    pub(crate) fn hostname(&self) -> &str {
        let mut host = self.host.as_str();
        if let Some(colon) = host.rfind(':')
            && valid_optional_port(&host.as_bytes()[colon..])
        {
            host = &host[..colon];
        }
        if host.starts_with('[') && host.ends_with(']') && host.len() >= 2 {
            host = &host[1..host.len() - 1];
        }
        host
    }
}

/// `mesh.loopback`: "localhost" in any case, or an address `net.ParseIP` reads as loopback (no zones).
pub(crate) fn loopback(host: &str) -> bool {
    if fold_eq(host, "localhost") {
        return true;
    }
    if let Ok(v4) = host.parse::<std::net::Ipv4Addr>() {
        return v4.is_loopback();
    }
    if !host.contains(':') {
        return false;
    }
    match host.parse::<std::net::Ipv6Addr>() {
        Ok(v6) => v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_urls_as_go() {
        let u = parse("https://login.example/").expect("parse");
        assert_eq!(
            (u.scheme.as_str(), u.host.as_str(), u.path.as_str()),
            ("https", "login.example", "/")
        );
        assert!(parse("https://a b/").is_none());
        assert!(parse("https://localhost:1:2/").is_none());
        assert!(parse("http://[::1]:8080").is_some_and(|u| loopback(u.hostname())));
        assert!(parse("https://[1.2.3.4]/").is_none());
        assert!(parse("https://u@h/").is_some_and(|u| u.user));
        assert!(parse("https://h/%zz").is_none());
        assert_eq!(
            parse("HTTPS://h/#").map(|u| u.scheme),
            Some("https".to_owned())
        );
        assert!(parse("https:opaque").is_some_and(|u| u.opaque == "opaque"));
    }
}
