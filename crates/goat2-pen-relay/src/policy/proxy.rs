//! Which address a request counts against (per-source caps and the WS ticket rate): the TCP peer, or, only when the
//! peer is a trusted proxy, the forwarded client (`CF-Connecting-IP` when trusted, else the right-most
//! `X-Forwarded-For` entry that is not itself a trusted proxy). An IPv4 address counts alone, an IPv6 address by its
//! /64.
//!
//! Ports: `pen/internal/relayserver/relayserver.go` (`parseRemoteAddrIP`, `addrSourceKey`, `isTrustedProxy`,
//! `clientSourceKey`).

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use hyper::header::HeaderMap;

use super::PolicyConfig;
use super::gostr::{lossy, trim};
use super::http::header;

/// An address as Go's `netip.ParseAddr` reads it: IPv6 may carry a zone, which no prefix contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GoAddr {
    pub ip: IpAddr,
    pub zoned: bool,
}

/// `netip.ParseAddr` (an IPv6 zone after `%` is kept as a flag; IPv4 takes none).
pub fn parse_addr(s: &str) -> Option<GoAddr> {
    if let Some((addr, zone)) = s.split_once('%') {
        if zone.is_empty() {
            return None;
        }
        return addr.parse::<Ipv6Addr>().ok().map(|v6| GoAddr {
            ip: IpAddr::V6(v6),
            zoned: true,
        });
    }
    s.parse::<IpAddr>()
        .ok()
        .map(|ip| GoAddr { ip, zoned: false })
}

/// `Addr.Unmap`: an IPv4-mapped IPv6 address becomes IPv4 (and loses any zone).
pub fn unmap(a: GoAddr) -> GoAddr {
    match a.ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => GoAddr {
                ip: IpAddr::V4(v4),
                zoned: false,
            },
            None => a,
        },
        IpAddr::V4(_) => a,
    }
}

/// `addrSourceKey`: the IPv4 address, or the IPv6 /64 as `<prefix>/64`.
pub fn addr_source_key(a: GoAddr) -> String {
    match unmap(a).ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let masked = u128::from(v6) & !((1u128 << 64) - 1);
            format!("{}/64", Ipv6Addr::from(masked))
        }
    }
}

/// `isTrustedProxy`: inside one of the trusted prefixes (a zoned address never is).
pub fn is_trusted_proxy(cfg: &PolicyConfig, a: GoAddr) -> bool {
    let a = unmap(a);
    !a.zoned && cfg.trust_proxy_cidrs.iter().any(|p| p.contains(&a.ip))
}

/// `clientSourceKey` for a request from `peer`.
pub fn client_source_key(cfg: &PolicyConfig, peer: SocketAddr, headers: &HeaderMap) -> String {
    addr_source_key(client_addr(cfg, peer, headers))
}

/// The address behind [`client_source_key`].
pub fn client_addr(cfg: &PolicyConfig, peer: SocketAddr, headers: &HeaderMap) -> GoAddr {
    let peer = unmap(GoAddr {
        ip: peer.ip(),
        zoned: false,
    });
    if !is_trusted_proxy(cfg, peer) {
        return peer;
    }
    if cfg.trust_cf_connecting_ip {
        let cf = lossy(header(headers, "cf-connecting-ip"));
        let cf = trim(&cf);
        if !cf.is_empty()
            && let Some(a) = parse_addr(cf)
        {
            return a;
        }
    }
    let vals: Vec<String> = headers
        .get_all("x-forwarded-for")
        .iter()
        .map(|v| lossy(v.as_bytes()))
        .collect();
    if !vals.is_empty() {
        let joined = vals.join(",");
        let mut leftmost = None;
        for part in joined.split(',').rev() {
            let Some(a) = parse_addr(trim(part)) else {
                continue;
            };
            let a = unmap(a);
            leftmost = Some(a);
            if !is_trusted_proxy(cfg, a) {
                return a;
            }
        }
        if let Some(a) = leftmost {
            return a;
        }
    }
    peer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(cidrs: &[&str], cf: bool) -> PolicyConfig {
        PolicyConfig {
            trust_proxy_cidrs: cidrs.iter().map(|c| c.parse().unwrap()).collect(),
            trust_cf_connecting_ip: cf,
            ..PolicyConfig::default()
        }
    }

    fn hdrs(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn untrusted_peers_count_as_themselves() {
        let c = cfg(&[], true);
        let h = hdrs(&[
            ("x-forwarded-for", "9.9.9.9"),
            ("cf-connecting-ip", "8.8.8.8"),
        ]);
        assert_eq!(
            client_source_key(&c, "1.2.3.4:5".parse().unwrap(), &h),
            "1.2.3.4"
        );
        let v6: SocketAddr = "[2001:db8:1:2:3:4:5:6]:9".parse().unwrap();
        assert_eq!(client_source_key(&c, v6, &h), "2001:db8:1:2::/64");
        let mapped: SocketAddr = "[::ffff:1.2.3.4]:9".parse().unwrap();
        assert_eq!(client_source_key(&c, mapped, &h), "1.2.3.4");
    }

    #[test]
    fn trusted_proxies_walk_forwarded_for_from_the_right() {
        let c = cfg(&["10.0.0.0/8"], false);
        let peer: SocketAddr = "10.0.0.1:1".parse().unwrap();
        let h = hdrs(&[
            ("x-forwarded-for", "6.6.6.6, 7.7.7.7"),
            ("x-forwarded-for", "10.1.1.1"),
            ("cf-connecting-ip", "8.8.8.8"),
        ]);
        assert_eq!(client_source_key(&c, peer, &h), "7.7.7.7");
        let all_trusted = hdrs(&[("x-forwarded-for", "10.2.2.2, bogus, 10.3.3.3")]);
        assert_eq!(client_source_key(&c, peer, &all_trusted), "10.2.2.2");
        let zoned = hdrs(&[("x-forwarded-for", "fe80::1%eth0")]);
        assert_eq!(client_source_key(&c, peer, &zoned), "fe80::/64");
        let c = cfg(&["10.0.0.0/8"], true);
        assert_eq!(client_source_key(&c, peer, &h), "8.8.8.8");
        assert_eq!(client_source_key(&c, peer, &HeaderMap::new()), "10.0.0.1");
    }
}
