//! MagicDNS name rules and Tailscale's address ranges (`pen/internal/magicdns/magicdns.go`).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use super::Error;
use crate::directaddrs::go_to_lower;

/// Tailscale's IPv4 range (CGNAT shared address space), as (network, prefix length).
pub const TAILNET_V4: (Ipv4Addr, u8) = (Ipv4Addr::new(100, 64, 0, 0), 10);

/// Tailscale's IPv6 ULA range, as (network, prefix length).
pub const TAILNET_V6: (std::net::Ipv6Addr, u8) = (
    std::net::Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0),
    48,
);

/// Tailscale's MagicDNS resolver.
pub const QUAD100: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 100, 100, 100)), 53);

/// The domain every MagicDNS name ends in.
pub const SUFFIX: &str = ".ts.net";

/// Reports whether ip is in Tailscale's ranges; an IPv4-mapped IPv6 address is judged as its IPv4 address
/// (`magicdns.go:44`). Zoned addresses do not exist in `std::net`.
pub fn tailnet(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            u32::from(v4) >> (32 - TAILNET_V4.1) == u32::from(TAILNET_V4.0) >> (32 - TAILNET_V4.1)
        }
        IpAddr::V6(v6) => {
            u128::from(v6) >> (128 - TAILNET_V6.1)
                == u128::from(TAILNET_V6.0) >> (128 - TAILNET_V6.1)
        }
    }
}

/// Returns raw's canonical form (lowercase, no trailing dot) when it is a MagicDNS name: at least a node label and a
/// tailnet label before "ts.net", each label 1 to 63 letters, digits or hyphens (no hyphen at either end), 253 bytes
/// at most (`magicdns.go:56`).
pub fn valid_name(raw: &str) -> Option<String> {
    let name = go_to_lower(raw.strip_suffix('.').unwrap_or(raw));
    if name.len() > 253 || !name.ends_with(SUFFIX) {
        return None;
    }
    let labels: Vec<&str> = name.split('.').collect();
    if labels.len() < 4 || !labels.iter().all(|l| valid_label(l)) {
        return None;
    }
    Some(name)
}

fn valid_label(l: &str) -> bool {
    let b = l.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && b[0] != b'-'
        && b[b.len() - 1] != b'-'
        && b.iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// Go's `net.SplitHostPort`: "host:port" with one colon, or "[host]:port".
fn go_split_host_port(hostport: &str) -> Option<(&str, &str)> {
    let i = hostport.rfind(':')?;
    let (host, j, k);
    if hostport.starts_with('[') {
        let end = hostport.find(']')?;
        if end + 1 != i {
            // Missing port, or too many colons.
            return None;
        }
        host = &hostport[1..end];
        (j, k) = (1, end + 1);
    } else {
        host = &hostport[..i];
        if host.contains(':') {
            return None;
        }
        (j, k) = (0, 0);
    }
    if hostport[j..].contains('[') || hostport[k..].contains(']') {
        return None;
    }
    Some((host, &hostport[i + 1..]))
}

/// Splits "<name>:<port>" into the canonical MagicDNS name and a port from 1 to 65535 written without leading zeros
/// (`magicdns.go:89`).
pub fn split_host_port(address: &str) -> Result<(String, u16), Error> {
    let (host, p) = go_split_host_port(address).ok_or(Error::InvalidName)?;
    let name = valid_name(host).ok_or(Error::InvalidName)?;
    if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::InvalidName);
    }
    match p.parse::<u16>() {
        Ok(port) if port != 0 && port.to_string() == p => Ok((name, port)),
        _ => Err(Error::InvalidName),
    }
}

/// "<name>:<port>" (`net.JoinHostPort`; a name never holds a colon, so no brackets).
pub fn join_host_port(name: &str, port: u16) -> String {
    if name.contains(':') {
        format!("[{name}]:{port}")
    } else {
        format!("{name}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_go() {
        assert_eq!(
            valid_name("Node.TailNet.ts.net.").as_deref(),
            Some("node.tailnet.ts.net")
        );
        assert_eq!(
            valid_name("\u{212A}.tailnet.ts.net").as_deref(),
            Some("k.tailnet.ts.net")
        );
        assert_eq!(
            valid_name("\u{130}.tailnet.ts.net").as_deref(),
            Some("i.tailnet.ts.net")
        );
        assert_eq!(valid_name("tailnet.ts.net"), None);
        assert_eq!(valid_name("-a.tailnet.ts.net"), None);
        assert_eq!(
            split_host_port("[node.t.ts.net]:443").unwrap(),
            ("node.t.ts.net".to_owned(), 443)
        );
        assert!(split_host_port("node.t.ts.net:0443").is_err());
        assert!(split_host_port("node.t.ts.net:+443").is_err());
        assert!(split_host_port("node.t.ts.net").is_err());
    }

    #[test]
    fn tailnet_ranges() {
        assert!(tailnet("100.64.0.1".parse().unwrap()));
        assert!(tailnet("100.127.255.255".parse().unwrap()));
        assert!(!tailnet("100.128.0.0".parse().unwrap()));
        assert!(tailnet("::ffff:100.100.1.1".parse().unwrap()));
        assert!(tailnet("fd7a:115c:a1e0:ab::1".parse().unwrap()));
        assert!(!tailnet("fd7a:115c:a1e1::1".parse().unwrap()));
    }
}
