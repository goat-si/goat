//! Egress checks shared by navigation, the connection proxy, and Layer 3 self-origin protection.
use futures_util::future::BoxFuture;
use goat2_contracts::blocked_browser_hosts::{is_own_port, url_is_blocked};
use goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction;
use goat2_secret_redaction::{AddressRange, address_range};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};
use url::Url;

/// Authoritative hosted GOAT control UI hosts (documentation host `docs.goat.si` is excluded).
const GOAT_CONTROL_EXACT_HOSTS: &[&str] = &[
    "app.trygoat.ai",
    "auth.trygoat.ai",
    "relay.trygoat.ai",
    "app.goat.si",
    "pair.goat.si",
    "goat2.app",
];

const GOAT_CONTROL_HOST_SUFFIXES: &[&str] = &[".app.trygoat.ai", ".app.goat.si", ".goat2.app"];

/// Dedicated GOAT host HTTP/WS control ports (dev/nightly/stable), Vite UI dev port, and WS bridge port.
const GOAT_CONTROL_PORTS: &[u16] = &[3873, 3874, 3875, 5733, 17831];

const GOAT_CONTROL_SCHEMES: &[&str] = &["goat2", "goat2-dev", "goat2-nightly"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AddressClass {
    Public,
    Loopback,
    Blocked,
}
#[derive(Clone, Copy)]
pub(crate) struct EgressOptions {
    pub allow_loopback: bool,
}
#[derive(Clone, Default)]
pub(crate) struct AgentPolicy {
    pub agent_access: bool,
    pub blocked_hosts: Vec<String>,
    /// None screens every capture.
    pub capture_redaction: Option<BrowserCaptureRedaction>,
}
impl AgentPolicy {
    pub(crate) fn refusal(&self, url: &str) -> Option<&'static str> {
        if !self.agent_access {
            Some("Agent browser access is turned off on this computer.")
        } else if is_goat_control_origin(url) {
            Some("This origin belongs to GOAT's own control UI and cannot be accessed by agents.")
        } else if url_is_blocked(url, &self.blocked_hosts) {
            Some(if is_own_port(url, &self.blocked_hosts) {
                "This port belongs to GOAT, and agents cannot open it while the Vault fence is on."
            } else {
                "A person blocked this browser host for agents on this computer."
            })
        } else {
            None
        }
    }
}

/// Parses an origin/URL or `host[:port]` / `:port` rule into canonical `(host, Option<port>)`.
pub(crate) fn parse_self_origin_entry(raw: &str) -> Option<(String, Option<u16>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(port_raw) = trimmed.strip_prefix(':') {
        let port = port_raw.parse::<u16>().ok().filter(|p| *p > 0)?;
        return Some((String::new(), Some(port)));
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}/")
    };
    let parsed = Url::parse(&with_scheme).ok()?;
    if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    let raw_host = parsed.host_str()?;
    if raw_host.contains('%') {
        return None;
    }
    let host = normalize(raw_host);
    if host.is_empty() {
        return None;
    }
    let port = if trimmed.contains("://") {
        parsed.port_or_known_default()
    } else {
        parsed.port()
    };
    Some((host, port))
}

fn env_goat_control_origins() -> Vec<(String, Option<u16>)> {
    let mut out = Vec::new();
    for key in ["GOAT2_WEB_URL", "GOAT2_DEV_ALLOWED_ORIGINS"] {
        if let Ok(val) = std::env::var(key) {
            for part in val.split(',') {
                if let Some(parsed) = parse_self_origin_entry(part) {
                    out.push(parsed);
                }
            }
        }
    }
    out
}

pub(crate) fn matches_self_origin_entry(
    host: &str,
    port: Option<u16>,
    entry_host: &str,
    entry_port: Option<u16>,
) -> bool {
    if let Some(ep) = entry_port
        && port != Some(ep)
    {
        return false;
    }
    if entry_host.is_empty() {
        return entry_port.is_some();
    }
    if let Some(suffix) = entry_host.strip_prefix("*.") {
        return host == suffix || host.ends_with(&format!(".{suffix}"));
    }
    host == entry_host
}

/// True when `(host, port)` targets GOAT's own control UI (built-in hosted origins, dedicated
/// control/bridge ports, live Vault-fence denied ports, or env-configured control origins).
pub(crate) fn is_goat_control_host_port(host: &str, port: Option<u16>) -> bool {
    let h = normalize(host);
    if h.is_empty() {
        return false;
    }
    if GOAT_CONTROL_EXACT_HOSTS.contains(&h.as_str())
        || GOAT_CONTROL_HOST_SUFFIXES
            .iter()
            .any(|suffix| h.ends_with(suffix))
    {
        return true;
    }
    if let Some(p) = port {
        if GOAT_CONTROL_PORTS.contains(&p) {
            return true;
        }
        if goat2_engine_api::vault_fence::denied_ports().contains(&p) {
            return true;
        }
    }
    env_goat_control_origins()
        .iter()
        .any(|(eh, ep)| matches_self_origin_entry(&h, port, eh, *ep))
}

/// True when `raw` (including `blob:` wrappers and `goat2*:` desktop schemes) targets GOAT's
/// own control UI origin or port.
pub(crate) fn is_goat_control_origin(raw: &str) -> bool {
    let mut current = raw.trim().to_owned();
    for _ in 0..3 {
        let Ok(parsed) = Url::parse(&current) else {
            return false;
        };
        if GOAT_CONTROL_SCHEMES.contains(&parsed.scheme()) {
            return true;
        }
        if parsed.scheme() == "blob" {
            current = parsed.path().to_owned();
            continue;
        }
        if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
            return false;
        }
        let Some(host) = parsed.host_str() else {
            return false;
        };
        return is_goat_control_host_port(host, parsed.port_or_known_default());
    }
    false
}

/// True when `ip` is a cloud metadata or link-local address (directly or carried in IPv6).
pub(crate) fn is_metadata_or_link_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local() || v4 == Ipv4Addr::new(100, 100, 100, 200),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let is_link_local = (s[0] & 0xffc0) == 0xfe80;
            let is_aws_imds = v6 == Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);
            if is_link_local || is_aws_imds {
                return true;
            }
            if let Some(v4) = carried_ipv4(v6)
                && is_metadata_or_link_local_ip(IpAddr::V4(v4))
            {
                return true;
            }
            // Local-use NAT64 (64:ff9b:1::/48) and Teredo (2001::/32) carrying metadata IPv4.
            if s[..3] == [0x64, 0xff9b, 1] {
                let embedded_a = Ipv4Addr::from_bits(
                    u32::from(s[3]) << 16 | u32::from(s[4] & 0xff) << 8 | u32::from(s[5] >> 8),
                );
                let embedded_b = Ipv4Addr::from_bits(u32::from(s[6]) << 16 | u32::from(s[7]));
                return is_metadata_or_link_local_ip(IpAddr::V4(embedded_a))
                    || is_metadata_or_link_local_ip(IpAddr::V4(embedded_b));
            }
            if s[..2] == [0x2001, 0] {
                let teredo_v4 =
                    Ipv4Addr::from_bits(u32::from(s[6] ^ 0xffff) << 16 | u32::from(s[7] ^ 0xffff));
                return is_metadata_or_link_local_ip(IpAddr::V4(teredo_v4));
            }
            false
        }
    }
}

/// The IPv4 address a mapped, NAT64 or 6to4 address stands for.
fn carried_ipv4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let s = ip.segments();
    let (high, low) = if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        (s[6], s[7])
    } else if s[0] == 0x2002 {
        (s[1], s[2])
    } else {
        return ip.to_ipv4_mapped();
    };
    Some(Ipv4Addr::from_bits(u32::from(high) << 16 | u32::from(low)))
}

pub(crate) fn classify_ip(ip: IpAddr, own: &[IpAddr]) -> AddressClass {
    use AddressClass::{Blocked, Loopback, Public};
    match address_range(ip) {
        AddressRange::Loopback => return Loopback,
        AddressRange::NonPublic => return Blocked,
        AddressRange::Public if own.contains(&ip) => return Blocked,
        AddressRange::Public => {}
    }
    let IpAddr::V6(v6) = ip else {
        return Public;
    };
    let Some(v4) = carried_ipv4(v6) else {
        return Public;
    };
    let carried = classify_ip(v4.into(), own);
    // Only a mapped address reaches this computer's own loopback.
    if carried == Loopback && v6.to_ipv4_mapped().is_none() {
        return Blocked;
    }
    carried
}

#[cfg(unix)]
pub(crate) fn own_non_loopback_addresses() -> Vec<IpAddr> {
    let mut result = Vec::new();
    let mut list = std::ptr::null_mut();
    // getifaddrs owns the linked list until freeifaddrs.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return result;
        }
        let mut p = list;
        while !p.is_null() {
            let addr = (*p).ifa_addr;
            if !addr.is_null() {
                let ip = match i32::from((*addr).sa_family) {
                    libc::AF_INET => {
                        let a = &*(addr.cast::<libc::sockaddr_in>());
                        Some(IpAddr::V4(Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes())))
                    }
                    libc::AF_INET6 => {
                        let a = &*(addr.cast::<libc::sockaddr_in6>());
                        Some(IpAddr::V6(a.sin6_addr.s6_addr.into()))
                    }
                    _ => None,
                };
                if let Some(ip) = ip
                    && !ip.is_loopback()
                {
                    result.push(ip);
                }
            }
            p = (*p).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    result
}
/// Every unicast address of this computer's network adapters except loopback, as getifaddrs answers on
/// Unix.
#[cfg(windows)]
pub(crate) fn own_non_loopback_addresses() -> Vec<IpAddr> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_FRIENDLY_NAME,
        GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6,
    };

    /// The size Microsoft's documentation starts with; the call names the size it needs instead.
    const FIRST_BYTES: u32 = 16 * 1024;
    /// The list may grow between two calls.
    const TRIES: usize = 4;

    let mut result = Vec::new();
    let mut size = FIRST_BYTES;
    for _ in 0..TRIES {
        // u64 elements keep the list aligned for its structures.
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        size = (buffer.len() * 8) as u32;
        let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: `first` points to `size` writable, aligned bytes; the reserved argument is null.
        let status = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                GAA_FLAG_SKIP_ANYCAST
                    | GAA_FLAG_SKIP_MULTICAST
                    | GAA_FLAG_SKIP_DNS_SERVER
                    | GAA_FLAG_SKIP_FRIENDLY_NAME,
                std::ptr::null(),
                first,
                &mut size,
            )
        };
        if status == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if status != NO_ERROR {
            break;
        }
        let mut adapter = first.cast_const();
        // SAFETY: on success the buffer holds a null-terminated list of adapters, each with a
        // null-terminated list of addresses whose sockaddr matches its family. All of it points into
        // `buffer`, which outlives these reads.
        unsafe {
            while let Some(a) = adapter.as_ref() {
                let mut unicast = a.FirstUnicastAddress.cast_const();
                while let Some(u) = unicast.as_ref() {
                    if let Some(addr) = u.Address.lpSockaddr.as_ref() {
                        let ip = match addr.sa_family {
                            AF_INET => {
                                let v4 = &*u.Address.lpSockaddr.cast::<SOCKADDR_IN>();
                                Some(IpAddr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()))
                            }
                            AF_INET6 => {
                                let v6 = &*u.Address.lpSockaddr.cast::<SOCKADDR_IN6>();
                                Some(IpAddr::from(v6.sin6_addr.u.Byte))
                            }
                            _ => None,
                        };
                        result.extend(ip.filter(|ip| !ip.is_loopback()));
                    }
                    unicast = u.Next;
                }
                adapter = a.Next;
            }
        }
        return result;
    }
    tracing::warn!("this computer's own network addresses could not be listed");
    result
}
pub(crate) fn normalize(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split('%')
        .next()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase()
}
pub(crate) fn is_metadata_hostname(host: &str) -> bool {
    let h = normalize(host);
    h.is_empty()
        || matches!(
            h.as_str(),
            "metadata.google.internal"
                | "metadata.goog"
                | "metadata.azure.internal"
                | "metadata"
                | "instance-data"
                | "instance-data.ec2.internal"
        )
        || h.ends_with(".metadata.google.internal")
        || h.ends_with(".metadata.goog")
        || h.ends_with(".metadata.azure.internal")
        || h.ends_with(".instance-data.ec2.internal")
}
pub(crate) fn is_explicit_loopback_host(host: &str) -> bool {
    let h = normalize(host);
    h == "localhost"
        || h.ends_with(".localhost")
        || h.parse()
            .ok()
            .is_some_and(|ip| classify_ip(ip, &[]) == AddressClass::Loopback)
}
pub(crate) fn is_allowed_egress_host(host: &str, opts: EgressOptions) -> bool {
    if host.contains('%') {
        return false;
    }
    let h = normalize(host);
    if is_metadata_hostname(&h) || is_goat_control_host_port(&h, None) {
        return false;
    }
    if let Ok(ip) = h.parse() {
        return match classify_ip(ip, &own_non_loopback_addresses()) {
            AddressClass::Public => true,
            AddressClass::Loopback => opts.allow_loopback,
            AddressClass::Blocked => false,
        };
    }
    opts.allow_loopback || !is_explicit_loopback_host(&h)
}
fn valid(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 8192 && !raw.bytes().any(|b| b < 32 || b == 127)
}
/// Whether a tab may load this address at the top level: http(s) to an allowed host or about:blank, the
/// schemes screen/tabs/agent_url.rs lets an agent ask for.
pub(crate) fn is_allowed_navigation_url(raw: &str, opts: EgressOptions) -> bool {
    if !valid(raw) {
        return false;
    }
    if raw.eq_ignore_ascii_case("about:blank") {
        return true;
    }
    if is_goat_control_origin(raw) {
        return false;
    }
    Url::parse(raw).ok().is_some_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some_and(|h| {
                !is_goat_control_host_port(h, u.port_or_known_default())
                    && is_allowed_egress_host(h, opts)
            })
    })
}
pub(crate) fn is_allowed_subrequest(
    initiator: Option<&str>,
    target: &str,
    opts: EgressOptions,
) -> bool {
    is_allowed_subrequest_depth(initiator, target, opts, 0)
}

fn is_allowed_subrequest_depth(
    initiator: Option<&str>,
    target: &str,
    opts: EgressOptions,
    depth: u8,
) -> bool {
    if depth >= 3 || !valid(target) || is_goat_control_origin(target) {
        return false;
    }
    let Ok(u) = Url::parse(target) else {
        return false;
    };
    if u.scheme() == "blob" {
        let inner = u.path();
        if inner.starts_with("null/") {
            return true;
        }
        return !is_goat_control_origin(inner)
            && is_allowed_subrequest_depth(initiator, inner, opts, depth + 1);
    }
    if !matches!(u.scheme(), "http" | "https" | "ws" | "wss") {
        return matches!(u.scheme(), "data" | "about");
    }
    let Some(h) = u.host_str() else {
        return false;
    };
    if is_goat_control_host_port(h, u.port_or_known_default()) || !is_allowed_egress_host(h, opts) {
        return false;
    }
    if !is_explicit_loopback_host(h) {
        return true;
    }
    initiator.and_then(|i| Url::parse(i).ok()).is_some_and(|i| {
        matches!(i.scheme(), "http" | "https")
            && i.host_str().is_some_and(is_explicit_loopback_host)
    })
}
pub(crate) type Lookup =
    dyn Fn(String, u16) -> BoxFuture<'static, io::Result<Vec<SocketAddr>>> + Send + Sync;
pub(crate) fn default_lookup(
    host: String,
    port: u16,
) -> BoxFuture<'static, io::Result<Vec<SocketAddr>>> {
    Box::pin(async move {
        Ok(tokio::net::lookup_host((host.as_str(), port))
            .await?
            .collect())
    })
}
pub(crate) async fn resolve_allowed_addresses(
    host: &str,
    port: u16,
    opts: EgressOptions,
    lookup: &Lookup,
) -> Option<Vec<SocketAddr>> {
    if host.contains('%') {
        return None;
    }
    let h = normalize(host);
    if is_goat_control_host_port(&h, Some(port)) || !is_allowed_egress_host(&h, opts) {
        return None;
    }
    let own = own_non_loopback_addresses();
    let addresses = if let Ok(ip) = h.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        lookup(h.clone(), port).await.ok()?
    };
    if addresses.is_empty()
        || addresses.iter().any(|a| {
            a.port() != port
                || match classify_ip(a.ip(), &own) {
                    AddressClass::Blocked => true,
                    AddressClass::Loopback => {
                        !opts.allow_loopback || !is_explicit_loopback_host(&h)
                    }
                    AddressClass::Public => false,
                }
        })
    {
        return None;
    }
    Some(addresses)
}
#[cfg(test)]
#[path = "egress_tests.rs"]
mod tests;
