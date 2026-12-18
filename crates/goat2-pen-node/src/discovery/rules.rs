//! The address rules of direct connections: which interface addresses are Tailscale addresses a tailnet listener
//! binds, which are LAN candidates (and why the others are not), which addresses mDNS may advertise, which published
//! addresses may be dialed, and which listener serves an address. Pure functions over [`IfaceAddr`] lists, so every
//! rule is checked without the machine's own interfaces.
//!
//! Owner: lane P2-F (discovery). Ports `pen/internal/daemon/addrs.go` (`tailscaleIface`, `tailscaleAddr`, `dialable`,
//! `directURLs`, `DirectClass`), `direct.go` (`virtualIface`, `tailnetBindIPs`, `serving`), `lanaddrs.go`
//! (`virtualOrTunnelIface`, `physicalIfaceName`, `lanSkip`, `lanAddrs`, `skippedLAN`) and `mdns.go`
//! (`mdnsPrivateAddr`).

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// One interface address and what the interface's flags say about it (Go's `IfaceAddr`). The zero flags are an
/// ordinary interface with a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfaceAddr {
    /// The interface's name (on Windows the adapter's friendly name).
    pub name: String,
    pub mtu: i32,
    pub addr: IpAddr,
    pub loopback: bool,
    pub point_to_point: bool,
    /// Up but not running: nobody can reach its address.
    pub no_carrier: bool,
}

impl IfaceAddr {
    /// An ordinary interface address (tests and fixtures).
    pub fn new(name: &str, mtu: i32, addr: IpAddr) -> Self {
        IfaceAddr {
            name: name.to_owned(),
            mtu,
            addr,
            loopback: false,
            point_to_point: false,
            no_carrier: false,
        }
    }
}

/// `Unmap` (a zone is never kept): an IPv4-mapped IPv6 address as IPv4.
pub fn unmap(ip: IpAddr) -> IpAddr {
    ip.to_canonical()
}

fn v4_in(ip: Ipv4Addr, net: [u8; 4], bits: u32) -> bool {
    let m = if bits == 0 {
        0
    } else {
        u32::MAX << (32 - bits)
    };
    u32::from(ip) & m == u32::from(Ipv4Addr::from(net)) & m
}

fn v6_in(ip: Ipv6Addr, net: Ipv6Addr, bits: u32) -> bool {
    let m = if bits == 0 {
        0
    } else {
        u128::MAX << (128 - bits)
    };
    u128::from(ip) & m == u128::from(net) & m
}

/// 100.64.0.0/10 (Tailscale's IPv4 range, shared address space).
pub fn tailscale_v4(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if v4_in(v4, [100, 64, 0, 0], 10))
}

/// fd7a:115c:a1e0::/48 (Tailscale's IPv6 range).
pub fn tailscale_v6(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if v6_in(v6, Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0), 48))
}

/// 169.254.0.0/16.
pub fn link_local_v4(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if v4_in(v4, [169, 254, 0, 0], 16))
}

/// fe80::/10.
pub fn link_local_v6(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if v6_in(v6, Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10))
}

/// Go's `IsPrivate`: RFC 1918 and fc00::/7.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => v6.segments()[0] & 0xfe00 == 0xfc00,
    }
}

fn is_link_local_unicast(ip: IpAddr) -> bool {
    link_local_v4(ip) || link_local_v6(ip)
}

fn is_link_local_multicast(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_in(v4, [224, 0, 0, 0], 24),
        IpAddr::V6(v6) => v6.segments()[0] & 0xff0f == 0xff02,
    }
}

fn is_interface_local_multicast(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if v6.segments()[0] & 0xff0f == 0xff01)
}

/// `tailscaleIface`: tailscale* (Linux, Windows) or a macOS utun with Tailscale's MTU of 1280.
pub fn tailscale_iface(name: &str, mtu: i32) -> bool {
    let n = name.to_lowercase();
    n.starts_with("tailscale") || n.starts_with("utun") && mtu == 1280
}

/// `tailscaleAddr`: in Tailscale's IPv6 range on a Tailscale interface, or in its IPv4 range on tailscale* or on a
/// Tailscale utun that also holds a Tailscale IPv6 address (`v6`, by interface name). Neither range alone is enough.
pub fn tailscale_addr(a: &IfaceAddr, v6: &HashSet<String>) -> bool {
    if tailscale_v6(a.addr) {
        return tailscale_iface(&a.name, a.mtu);
    }
    if !tailscale_v4(a.addr) {
        return false;
    }
    a.name.to_lowercase().starts_with("tailscale")
        || tailscale_iface(&a.name, a.mtu) && v6.contains(&a.name)
}

fn has_prefix(name: &str, prefixes: &[&str]) -> bool {
    let n = name.to_lowercase();
    prefixes.iter().any(|p| n.starts_with(p))
}

/// `virtualIface`: container and VM bridges, veth pairs and macOS's bridges and peer-to-peer links.
pub fn virtual_iface(name: &str) -> bool {
    has_prefix(
        name,
        &[
            "bridge", "docker", "veth", "br-", "virbr", "vmnet", "vboxnet", "cni", "flannel",
            "cali", "podman", "lxc", "lxd", "awdl", "llw", "anpi",
        ],
    )
}

/// `virtualOrTunnelIface`: everything [`virtual_iface`] names, VPN and tunnel interfaces (Tailscale's included) and
/// Windows' virtual adapters by their friendly names.
pub fn virtual_or_tunnel_iface(name: &str) -> bool {
    if virtual_iface(name) {
        return true;
    }
    if has_prefix(
        name,
        &[
            "utun",
            "tun",
            "tap",
            "wg",
            "ppp",
            "ipsec",
            "gif",
            "stf",
            "zt",
            "tailscale",
            "nordlynx",
            "vnet",
            "vmenet",
            "feth",
            "dummy",
            "kube",
            "tunl",
            "sit",
            "ip6tnl",
            "gre",
            "incusbr",
            "nebula",
            "ham",
            "vxlan",
            "geneve",
            "macvtap",
            "cbr",
            "weave",
            "ipip",
            "vti",
            "proton",
            "cilium",
            "wwan",
            "wwp",
            "rmnet",
        ],
    ) {
        return true;
    }
    let n = name.to_lowercase();
    [
        "vethernet",
        "hyper-v",
        "wsl",
        "virtualbox",
        "vmware",
        "vpn",
        "tailscale",
        "zerotier",
        "wireguard",
        "openvpn",
        "tap-windows",
        "docker",
        "npcap",
        "bluetooth",
        "loopback",
        "pseudo-interface",
        "teredo",
        "isatap",
        "hamachi",
        "local area connection*",
    ]
    .iter()
    .any(|s| n.contains(s))
}

/// `physicalIfaceName`: en*, eth*, wl* and Windows' Ethernet, Wi-Fi and WLAN.
pub fn physical_iface_name(name: &str) -> bool {
    has_prefix(name, &["en", "eth", "wl", "wi-fi", "wifi", "wireless"])
}

/// `tailnetBindIPs`: this machine's Tailscale addresses on a Tailscale interface, never on a virtual bridge or
/// another VPN's utun, unique and sorted (IPv4 first).
pub fn tailnet_bind_ips(ifaces: &[IfaceAddr]) -> Vec<IpAddr> {
    let v6: HashSet<String> = ifaces
        .iter()
        .filter(|a| tailscale_v6(a.addr))
        .map(|a| a.name.clone())
        .collect();
    let mut out: Vec<IpAddr> = Vec::new();
    for a in ifaces {
        if virtual_iface(&a.name) || a.name.to_lowercase().starts_with("utun") && a.mtu != 1280 {
            continue;
        }
        let ip = unmap(a.addr);
        let probe = IfaceAddr {
            addr: ip,
            ..a.clone()
        };
        if !tailscale_addr(&probe, &v6) || out.contains(&ip) {
            continue;
        }
        out.push(ip);
    }
    out.sort();
    out
}

/// `lanSkip`: why an interface address is never a LAN candidate, or "" for one that is.
pub fn lan_skip(a: &IfaceAddr) -> &'static str {
    let ip = unmap(a.addr);
    if a.loopback || ip.is_loopback() {
        "loopback"
    } else if !ip.is_ipv4() {
        "not IPv4"
    } else if link_local_v4(ip) {
        "link-local, no DHCP lease"
    } else if !is_private(ip) {
        "not a private address"
    } else if a.no_carrier {
        "no link"
    } else if a.point_to_point {
        "tunnel"
    } else if virtual_or_tunnel_iface(&a.name) {
        "virtual adapter"
    } else {
        ""
    }
}

/// `lanAddrs`: the LAN candidates, each once: the default route's interface first, then Wi-Fi and Ethernet by name,
/// then the rest, each group in interface order.
pub fn lan_addrs(ifaces: &[IfaceAddr], default_route: Option<IpAddr>) -> Vec<IpAddr> {
    let def_iface = default_route.and_then(|ip| {
        ifaces
            .iter()
            .find(|a| unmap(a.addr) == ip && lan_skip(a).is_empty())
            .map(|a| a.name.clone())
    });
    let rank = |a: &IfaceAddr| match &def_iface {
        Some(n) if *n == a.name => 0,
        _ if physical_iface_name(&a.name) => 1,
        _ => 2,
    };
    let mut picked: Vec<&IfaceAddr> = ifaces.iter().filter(|a| lan_skip(a).is_empty()).collect();
    picked.sort_by_key(|a| rank(a));
    let mut out = Vec::new();
    for a in picked {
        let ip = unmap(a.addr);
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

/// `skippedLAN`: the private or link-local IPv4 addresses (not loopback, not Tailscale's) the rules left out, with
/// why; at most 4, then "...".
pub fn skipped_lan(ifaces: &[IfaceAddr]) -> Vec<String> {
    let mut out = Vec::new();
    for a in ifaces {
        let ip = unmap(a.addr);
        let why = lan_skip(a);
        if why.is_empty()
            || !ip.is_ipv4()
            || a.loopback
            || ip.is_loopback()
            || !is_private(ip) && !link_local_v4(ip)
            || tailscale_iface(&a.name, a.mtu)
        {
            continue;
        }
        if out.len() == 4 {
            out.push("...".to_owned());
            break;
        }
        out.push(format!("{} {ip} ({why})", a.name));
    }
    out
}

/// `mdnsPrivateAddr`: RFC 1918, link-local and Tailscale's ranges; never a public address.
pub fn mdns_private_addr(ip: IpAddr) -> bool {
    let ip = unmap(ip);
    match ip {
        IpAddr::V4(_) => is_private(ip) || link_local_v4(ip) || tailscale_v4(ip),
        IpAddr::V6(_) => link_local_v6(ip) || tailscale_v6(ip),
    }
}

/// `dialable`: never loopback (unless `loopback_ok`, tests only), link-local, multicast or unspecified.
pub fn dialable(ip: IpAddr, loopback_ok: bool) -> bool {
    if ip.is_loopback() {
        return loopback_ok;
    }
    !ip.is_unspecified()
        && !is_link_local_unicast(ip)
        && !is_link_local_multicast(ip)
        && !is_interface_local_multicast(ip)
        && !ip.is_multicast()
}

/// `directURLs`: a member's direct candidates, the `ws://` URLs of the dialable canonical addresses it signed.
pub fn direct_urls(addrs: &[String], loopback_ok: bool) -> Vec<String> {
    addrs
        .iter()
        .filter(|a| goat2_pen_proto::mesh::record::valid_addr(a))
        .filter(|a| {
            a.parse::<SocketAddr>()
                .is_ok_and(|ap| dialable(ap.ip(), loopback_ok))
        })
        .map(|a| format!("ws://{a}"))
        .collect()
}

/// `DirectClass`: "tailscale", "lan" (private, link-local, loopback) or "other" for a `ws://ip:port` URL.
pub fn direct_class(u: &str) -> &'static str {
    let Ok(ap) = u.strip_prefix("ws://").unwrap_or(u).parse::<SocketAddr>() else {
        return "other";
    };
    let ip = unmap(ap.ip());
    if tailscale_v4(ip) || tailscale_v6(ip) {
        "tailscale"
    } else if is_private(ip) || is_link_local_unicast(ip) || ip.is_loopback() {
        "lan"
    } else {
        "other"
    }
}

/// `serving`: the address and port a direct session to `ip` reaches: a listener bound to `ip`, else a wildcard one.
pub fn serving(listeners: &[SocketAddr], ip: IpAddr) -> Option<SocketAddr> {
    let ip = unmap(ip);
    listeners
        .iter()
        .find(|l| unmap(l.ip()) == ip)
        .or_else(|| listeners.iter().find(|l| l.ip().is_unspecified()))
        .map(|l| SocketAddr::new(ip, l.port()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn a(name: &str, mtu: i32, addr: &str) -> IfaceAddr {
        IfaceAddr::new(name, mtu, ip(addr))
    }

    #[test]
    fn tailnet_binds_only_tailscale_interfaces() {
        let ifaces = [
            a("en0", 1500, "192.168.1.5"),
            a("utun4", 1280, "fd7a:115c:a1e0::1"),
            a("utun4", 1280, "100.100.1.2"),
            a("utun5", 1400, "100.101.1.2"),
            a("docker0", 1500, "100.64.0.9"),
            a("tailscale0", 1280, "100.64.0.3"),
            a("eth1", 1500, "100.64.0.4"),
            a("utun6", 1280, "100.102.0.1"),
        ];
        assert_eq!(
            tailnet_bind_ips(&ifaces),
            [ip("100.64.0.3"), ip("100.100.1.2"), ip("fd7a:115c:a1e0::1")]
        );
    }

    #[test]
    fn lan_candidates_and_their_order() {
        let mut down = a("en5", 1500, "192.168.9.9");
        down.no_carrier = true;
        let mut p2p = a("ppp0", 1500, "10.8.0.2");
        p2p.point_to_point = true;
        let ifaces = [
            a("bridge100", 1500, "192.168.64.1"),
            a("foo0", 1500, "10.0.0.7"),
            a("en0", 1500, "192.168.1.5"),
            a("eth1", 1500, "172.16.0.5"),
            a("en0", 1500, "fe80::1"),
            a("en1", 1500, "169.254.3.4"),
            a("en2", 1500, "8.8.4.4"),
            down,
            p2p,
        ];
        assert_eq!(
            lan_addrs(&ifaces, Some(ip("172.16.0.5"))),
            [ip("172.16.0.5"), ip("192.168.1.5"), ip("10.0.0.7")]
        );
        assert_eq!(lan_addrs(&ifaces, None)[0], ip("192.168.1.5"));
        assert_eq!(
            skipped_lan(&ifaces),
            [
                "bridge100 192.168.64.1 (virtual adapter)",
                "en1 169.254.3.4 (link-local, no DHCP lease)",
                "en5 192.168.9.9 (no link)",
                "ppp0 10.8.0.2 (tunnel)"
            ]
        );
    }

    #[test]
    fn dial_and_class_rules() {
        assert!(!dialable(ip("127.0.0.1"), false));
        assert!(dialable(ip("127.0.0.1"), true));
        assert!(!dialable(ip("fe80::1"), false));
        assert!(!dialable(ip("224.0.0.251"), false));
        assert!(!dialable(ip("::"), false));
        assert!(dialable(ip("10.0.0.1"), false));
        assert_eq!(
            direct_urls(
                &["10.0.0.1:7".into(), "[fe80::1]:7".into(), "bad".into()],
                false
            ),
            ["ws://10.0.0.1:7"]
        );
        assert_eq!(direct_class("ws://100.64.1.1:1"), "tailscale");
        assert_eq!(direct_class("ws://[fd7a:115c:a1e0::5]:1"), "tailscale");
        assert_eq!(direct_class("ws://192.168.1.1:1"), "lan");
        assert_eq!(direct_class("ws://8.8.8.8:1"), "other");
        assert_eq!(direct_class("nonsense"), "other");
        assert!(mdns_private_addr(ip("10.1.1.1")));
        assert!(mdns_private_addr(ip("fe80::2")));
        assert!(!mdns_private_addr(ip("8.8.8.8")));
        assert!(!mdns_private_addr(ip("fd00::1")));
    }

    #[test]
    fn serving_prefers_a_bound_listener() {
        let ls: Vec<SocketAddr> = vec!["[::]:9".parse().unwrap(), "10.0.0.1:7".parse().unwrap()];
        assert_eq!(
            serving(&ls, ip("10.0.0.1")),
            Some("10.0.0.1:7".parse().unwrap())
        );
        assert_eq!(
            serving(&ls, ip("10.0.0.2")),
            Some("10.0.0.2:9".parse().unwrap())
        );
        assert_eq!(serving(&ls[1..], ip("10.0.0.2")), None);
    }
}
