//! Egress checks shared by navigation and the connection proxy.
use futures_util::future::BoxFuture;
use goat2_contracts::blocked_browser_hosts::{is_own_port, url_is_blocked};
use goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction;
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
};
use url::Url;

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

pub(crate) fn classify_ip(ip: IpAddr, own: &[IpAddr]) -> AddressClass {
    use AddressClass::{Blocked, Loopback, Public};
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            if a == 127 {
                return Loopback;
            }
            if a == 0
                || a == 10
                || (a == 100 && (64..=127).contains(&b))
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && ((b == 0 && c == 0) || b == 168))
                || (a == 198 && (b == 18 || b == 19))
                || a >= 224
                || own.contains(&ip)
            {
                Blocked
            } else {
                Public
            }
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            if v.is_loopback() {
                return Loopback;
            }
            if let Some(v4) = v.to_ipv4_mapped() {
                return classify_ip(v4.into(), own);
            }
            if s[..6] == [0, 0, 0, 0, 0, 0] {
                return Blocked;
            }
            let embedded = if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                Some((s[6], s[7]))
            } else if s[0] == 0x2002 {
                Some((s[1], s[2]))
            } else {
                None
            };
            if let Some((hi, lo)) = embedded {
                let v4 = Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
                return if classify_ip(v4.into(), own) == Public {
                    Public
                } else {
                    Blocked
                };
            }
            if s[..6] == [0, 0, 0, 0, 0xffff, 0]
                || s[..3] == [0x64, 0xff9b, 1]
                || (s[0] == 0x2001 && s[1] == 0)
                || s[0] & 0xfe00 == 0xfc00
                || s[0] & 0xffc0 == 0xfe80
                || s[0] & 0xffc0 == 0xfec0
                || s[0] & 0xff00 == 0xff00
                || own.contains(&ip)
            {
                Blocked
            } else {
                Public
            }
        }
    }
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
                | "metadata"
                | "instance-data"
                | "instance-data.ec2.internal"
        )
        || h.ends_with(".metadata.google.internal")
        || h.ends_with(".metadata.goog")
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
    let h = normalize(host);
    if is_metadata_hostname(&h) {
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
    Url::parse(raw).ok().is_some_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str()
                .is_some_and(|h| is_allowed_egress_host(h, opts))
    })
}
pub(crate) fn is_allowed_subrequest(
    initiator: Option<&str>,
    target: &str,
    opts: EgressOptions,
) -> bool {
    if !valid(target) {
        return false;
    }
    let Ok(u) = Url::parse(target) else {
        return false;
    };
    if !matches!(u.scheme(), "http" | "https" | "ws" | "wss") {
        return matches!(u.scheme(), "data" | "blob" | "about");
    }
    let Some(h) = u.host_str() else {
        return false;
    };
    if !is_allowed_egress_host(h, opts) {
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
    let h = normalize(host);
    if !is_allowed_egress_host(&h, opts) {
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
