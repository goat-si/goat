//! The value checks of `relay serve`'s flags that build relay settings (`relaycmd.go` `parseTrafficNodes`,
//! `loopbackHost`; `relaycmd_security.go` `parseTrustProxyCIDRs`, `parseWSTicketAllowedOrigins`,
//! `parseQuotaFlags`, `validateAdminConfig`), with Go's messages. `goat2-pen-cli`'s `verbs/relay/serve.rs`
//! parses the command line and calls them; they live here because their results are this crate's types.

use std::collections::{BTreeSet, HashSet};
use std::net::IpAddr;

use goat2_pen_proto::control::goquote::go_quote;
use goat2_pen_proto::identity::valid_node_id;
use ipnet::IpNet;

use crate::accounting::{MAX_TRAFFIC_NODES, Quota};
use crate::webhook_ingress::{IngressSettings, WebhookListenerConfig, normalize_host};

/// `defaultAdminListen`: where `--admin-token` alone puts the admin listener.
pub const DEFAULT_ADMIN_LISTEN: &str = "127.0.0.1:9090";

fn q(s: &str) -> String {
    go_quote(s.as_bytes())
}

/// `loopbackHost`: `localhost`, or an IP address in a loopback range (an IPv4-mapped IPv6 address counts as its
/// IPv4 address, as Go's `net.IP.IsLoopback`).
pub fn loopback_host(host: &str) -> bool {
    if host == "localhost" {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.is_loopback(),
        Ok(IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.is_loopback(),
            None => v6.is_loopback(),
        },
        Err(_) => false,
    }
}

/// `net.SplitHostPort`: `host:port`, `[host]:port` or `[host%zone]:port`; the error is Go's `*AddrError` text.
pub fn split_host_port(hostport: &str) -> Result<(String, String), String> {
    let addr_err = |why: &str| format!("address {hostport}: {why}");
    let Some(i) = hostport.rfind(':') else {
        return Err(addr_err("missing port in address"));
    };
    let (host, j, k);
    if hostport.starts_with('[') {
        let Some(end) = hostport.find(']') else {
            return Err(addr_err("missing ']' in address"));
        };
        match hostport.as_bytes().get(end + 1) {
            None => return Err(addr_err("missing port in address")),
            Some(b':') if end + 1 == i => {}
            Some(b':') => return Err(addr_err("too many colons in address")),
            Some(_) => return Err(addr_err("missing port in address")),
        }
        host = &hostport[1..end];
        j = 1;
        k = end + 1;
    } else {
        host = &hostport[..i];
        if host.contains(':') {
            return Err(addr_err("too many colons in address"));
        }
        j = 0;
        k = 0;
    }
    if hostport[j..].contains('[') {
        return Err(addr_err("unexpected '[' in address"));
    }
    if hostport[k..].contains(']') {
        return Err(addr_err("unexpected ']' in address"));
    }
    Ok((host.to_owned(), hostport[i + 1..].to_owned()))
}

/// `parseTrafficNodes`: full node ids separated by commas (blanks ignored), at most
/// [`MAX_TRAFFIC_NODES`] of them.
pub fn parse_traffic_nodes(list: &str) -> Result<BTreeSet<String>, String> {
    let mut nodes = BTreeSet::new();
    for id in list.split(',') {
        let id = id.trim();
        if id.is_empty() {
            continue;
        }
        if !valid_node_id(id) {
            return Err(format!(
                "--traffic-nodes wants full node ids (26 characters of a-z and 2-7, as goat2-pen ls --json shows), not {}",
                q(id)
            ));
        }
        nodes.insert(id.to_owned());
    }
    if nodes.len() > MAX_TRAFFIC_NODES {
        return Err(format!(
            "--traffic-nodes lists {} node ids; at most {MAX_TRAFFIC_NODES}",
            nodes.len()
        ));
    }
    Ok(nodes)
}

/// `netip.ParsePrefix`: an address, `/` and a decimal length without a sign or leading zeros; no zone.
fn parse_prefix(s: &str) -> Option<IpNet> {
    let (addr, bits) = s.split_once('/')?;
    if addr.contains('%') || bits.is_empty() || !bits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if bits.len() > 1 && bits.starts_with('0') {
        return None;
    }
    let bits: u8 = bits.parse().ok()?;
    let ip: IpAddr = addr.parse().ok()?;
    IpNet::new(ip, bits).ok()
}

/// `parseTrustProxyCIDRs`: comma-separated prefixes, each masked to its network.
pub fn parse_trust_proxy_cidrs(raw: &str) -> Result<Vec<IpNet>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some(p) = parse_prefix(part) else {
            return Err(format!(
                "--trust-proxy-cidrs: invalid CIDR {} (want e.g. 127.0.0.1/32 or 173.245.48.0/20)",
                q(part)
            ));
        };
        out.push(p.trunc());
    }
    Ok(out)
}

/// The parts of an origin Go's `url.Parse` would give: the lower-case scheme, the host with its port as `u.Host`
/// holds it (percent escapes decoded), and whether a user, a path, a query or a fragment is present (an empty
/// query or fragment, as in `https://host?`, is none). `None` when Go would fail to parse it.
struct OriginParts {
    scheme: String,
    host: String,
    extra: bool,
}

fn parse_origin(s: &str) -> Option<OriginParts> {
    // url.Parse refuses ASCII control characters anywhere.
    if s.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let (s, fragment) = match s.split_once('#') {
        Some((before, after)) => (before, !after.is_empty()),
        None => (s, false),
    };
    let (scheme, rest) = s.split_once(':')?;
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic()
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    let Some(rest) = rest.strip_prefix("//") else {
        // An opaque URL ("https:host") has no host.
        return Some(OriginParts {
            scheme,
            host: String::new(),
            extra: true,
        });
    };
    let (rest, query) = match rest.split_once('?') {
        Some((before, after)) => (before, !after.is_empty()),
        None => (rest, false),
    };
    let end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let (user, host) = match authority.rfind('@') {
        Some(i) => (true, &authority[i + 1..]),
        None => (false, authority),
    };
    let host = go_parse_host(host)?;
    Some(OriginParts {
        scheme,
        host,
        extra: user || !path.is_empty() || query || fragment,
    })
}

/// Go's `parseHost` (Go 1.26.11, strict colons): a bracketed IPv6 literal starting the host (an RFC 6874 zone after `%25`) with an
/// optional `:port`; else a name whose port starts at its first colon and must be digits; every ASCII byte one of
/// letters, digits, `-._~!$&'()*+,;=:[]<>"`, and percent escapes only of non-ASCII bytes or `%25`. The host with its
/// escapes decoded, as `u.Host`.
fn go_parse_host(host: &str) -> Option<String> {
    if let Some(open) = host.rfind('[') {
        // Go 1.26.11: a `[` anywhere but at the start is an invalid IP-literal (`https://a[::1]`, `[[::1]`).
        if open != 0 {
            return None;
        }
        let close = host.rfind(']')?;
        let colon_port = &host[close + 1..];
        if !valid_optional_port(colon_port) {
            return None;
        }
        let hostname = &host[open + 1..close];
        let unescaped = match hostname.find("%25") {
            Some(z) => {
                let addr = go_unescape(&hostname[..z], false)?;
                let zone = go_unescape(&hostname[z..], true)?;
                format!("{addr}{zone}")
            }
            None => go_unescape(hostname, false)?,
        };
        // netip.ParseAddr: an IPv6 address with an optional non-empty zone; IPv4 is not an IP-literal.
        let (addr, zone) = match unescaped.split_once('%') {
            Some((a, z)) => (a, Some(z)),
            None => (unescaped.as_str(), None),
        };
        if zone.is_some_and(str::is_empty) || addr.parse::<std::net::Ipv6Addr>().is_err() {
            return None;
        }
        return Some(format!("[{unescaped}]{colon_port}"));
    }
    if let Some(i) = host.find(':')
        && !valid_optional_port(&host[i..])
    {
        return None;
    }
    go_unescape(host, false)
}

/// `validOptionalPort`: empty, or a colon and digits.
fn valid_optional_port(port: &str) -> bool {
    match port.strip_prefix(':') {
        None => port.is_empty(),
        Some(digits) => digits.bytes().all(|b| b.is_ascii_digit()),
    }
}

/// The ASCII bytes Go's `shouldEscape` lets through in a host or a zone.
fn host_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:[]<>\"".contains(&c)
}

/// Go's `unescape` in `encodeHost` mode (or `encodeZone` when `zone`).
fn go_unescape(s: &str, zone: bool) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'%' {
            let hex = |x: u8| (x as char).to_digit(16);
            let (Some(hi), Some(lo)) = (
                b.get(i + 1).and_then(|x| hex(*x)),
                b.get(i + 2).and_then(|x| hex(*x)),
            ) else {
                return None;
            };
            let v = (hi * 16 + lo) as u8;
            let pct25 = &b[i..i + 3] == b"%25";
            if !zone && hi < 8 && !pct25 {
                return None;
            }
            if zone && !pct25 && v != b' ' && (v >= 0x80 || !host_byte(v)) {
                // Go asks shouldEscape(v, encodeHost), which is true for every byte at or past 0x80 too.
                return None;
            }
            out.push(v);
            i += 3;
            continue;
        }
        if c < 0x80 && !host_byte(c) {
            return None;
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// `u.Hostname()`: the host without its port and brackets.
fn hostname(host: &str) -> &str {
    if let Some(inner) = host.strip_prefix('[') {
        return inner.split(']').next().unwrap_or("");
    }
    match host.rfind(':') {
        Some(i) => &host[..i],
        None => host,
    }
}

/// `parseWSTicketAllowedOrigins`: comma-separated `https://host[:port]` origins (`http://` on loopback only),
/// each `scheme://<lower-case host>`, duplicates dropped. Empty means the relay's defaults.
pub fn parse_ws_ticket_allowed_origins(raw: &str) -> Result<Vec<String>, String> {
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err("--ws-ticket-allowed-origins: empty origin entry".to_owned());
        }
        let parsed = parse_origin(part).filter(|o| {
            (o.scheme == "https" || o.scheme == "http") && !o.host.is_empty() && !o.extra
        });
        let Some(o) = parsed else {
            return Err(format!(
                "--ws-ticket-allowed-origins: invalid origin {} (want https://host[:port])",
                q(part)
            ));
        };
        if o.scheme == "http" && !loopback_host(hostname(&o.host)) {
            return Err(format!(
                "--ws-ticket-allowed-origins: insecure non-loopback origin {} (want https://)",
                q(part)
            ));
        }
        let canonical = format!("{}://{}", o.scheme, o.host.to_lowercase());
        if seen.insert(canonical.clone()) {
            out.push(canonical);
        }
    }
    Ok(out)
}

/// `parseQuotaFlags`: MiB/s, frames/s and sessions/s per account, each finite and at least 0 (0 is off). Bursts:
/// 4 s of bytes but at least 1 MiB, 2 s of frames and 4 s of sessions, each at least 1.
pub fn parse_quota_flags(rate_mib: f64, fps: f64, sessions_per_sec: f64) -> Result<Quota, String> {
    for (name, val) in [
        ("--quota-rate-mib", rate_mib),
        ("--quota-fps", fps),
        ("--quota-sessions-per-sec", sessions_per_sec),
    ] {
        if !val.is_finite() || val < 0.0 {
            return Err(format!("{name} must be a finite number >= 0"));
        }
    }
    let mut quota = Quota::default();
    if rate_mib > 0.0 {
        quota.bytes_per_sec = rate_mib * f64::from(1u32 << 20);
        quota.burst_bytes = (4.0 * quota.bytes_per_sec).max(f64::from(1u32 << 20));
    }
    if fps > 0.0 {
        quota.frames_per_sec = fps;
        quota.burst_frames = (2.0 * fps).max(1.0);
    }
    if sessions_per_sec > 0.0 {
        quota.sessions_per_sec = sessions_per_sec;
        quota.burst_sessions = (4.0 * sessions_per_sec).max(1.0);
    }
    Ok(quota)
}

/// `validateAdminConfig`: the admin listener's address, empty for none. A token without an address listens on
/// [`DEFAULT_ADMIN_LISTEN`]; a non-loopback address needs `--admin-token`; the two tokens must differ.
pub fn validate_admin_config(
    admin_listen: &str,
    admin_token: &str,
    admin_stream_token: &str,
) -> Result<String, String> {
    let mut listen = admin_listen.trim().to_owned();
    let token = admin_token.trim();
    let stream = admin_stream_token.trim();
    if !token.is_empty() && !stream.is_empty() && token == stream {
        return Err("--admin-stream-token must differ from --admin-token".to_owned());
    }
    if listen.is_empty() && (!token.is_empty() || !stream.is_empty()) {
        listen = DEFAULT_ADMIN_LISTEN.to_owned();
    }
    if listen.is_empty() {
        return Ok(String::new());
    }
    let (host, _) = split_host_port(&listen)
        .map_err(|e| format!("--admin-listen: invalid host:port {}: {e}", q(&listen)))?;
    if !loopback_host(&host) && token.is_empty() {
        return Err("--admin-listen on a non-loopback address requires --admin-token".to_owned());
    }
    Ok(listen)
}

/// The `--webhook-*` flags as given.
#[derive(Clone, Debug, Default)]
pub struct WebhookFlags {
    pub listen: String,
    pub host: String,
    pub state: String,
    pub store_deadline_ms: i64,
    pub cert: String,
    pub key: String,
}

/// The webhook listener the flags ask for; none without `--webhook-listen`.
pub fn parse_webhook_flags(
    flags: WebhookFlags,
    entitlement_keys: bool,
) -> Result<Option<WebhookListenerConfig>, String> {
    if flags.listen.is_empty() {
        let stray = [&flags.host, &flags.state, &flags.cert, &flags.key];
        return if stray.iter().all(|v| v.is_empty()) {
            Ok(None)
        } else {
            Err("--webhook-host, --webhook-state, --webhook-cert and --webhook-key need --webhook-listen".to_owned())
        };
    }
    let (host, _) = split_host_port(&flags.listen).map_err(|e| {
        format!(
            "--webhook-listen: invalid host:port {}: {e}",
            q(&flags.listen)
        )
    })?;
    if !entitlement_keys {
        return Err(
            "--webhook-listen needs entitlement keys: only an entitled account may register a webhook"
                .to_owned(),
        );
    }
    let public_host = normalize_host(&flags.host)
        .ok_or_else(|| format!("--webhook-host wants a DNS name, not {}", q(&flags.host)))?;
    if flags.state.is_empty() {
        return Err("--webhook-listen needs --webhook-state <file>".to_owned());
    }
    if flags.cert.is_empty() != flags.key.is_empty() {
        return Err("--webhook-cert and --webhook-key go together".to_owned());
    }
    if flags.cert.is_empty() && !loopback_host(&host) {
        return Err(
            "--webhook-listen without --webhook-cert listens on loopback only (e.g. 127.0.0.1:8090)"
                .to_owned(),
        );
    }
    let store_deadline_ms = u64::try_from(flags.store_deadline_ms).unwrap_or(0);
    IngressSettings::with_store_deadline_ms(store_deadline_ms)
        .map_err(|_| "--webhook-store-deadline-ms must be from 2000 to 10000".to_owned())?;
    Ok(Some(WebhookListenerConfig {
        store_deadline_ms,
        tls: (!flags.cert.is_empty()).then(|| (flags.cert.into(), flags.key.into())),
        ..WebhookListenerConfig::new(flags.listen, public_host, flags.state.into())
    }))
}

/// `ValidRoomID` = `ValidAccountID` (`entitlement.go:54-93`, P3-C's): 1 to 128 ASCII characters, the first a letter
/// or digit, the rest letters, digits, `_`, `-`, `.` or `:`, and no `..`. Kept here for `--entitlement-room`
/// until the wiring can share P3-C's.
pub fn valid_room_id(id: &str) -> bool {
    let b = id.as_bytes();
    if b.is_empty() || b.len() > 128 || !b[0].is_ascii_alphanumeric() || id.contains("..") {
        return false;
    }
    b[1..]
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
}

#[cfg(test)]
mod tests;
