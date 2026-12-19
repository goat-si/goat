//! What the per-source caps and budgets count (`sourceKey`, `addrSourceKey`, `relayserver.go:313-357`): an IPv4
//! address, or an IPv6 /64, since one IPv6 host usually holds a whole /64. IPv4-mapped IPv6 addresses count as their
//! IPv4 address. Which proxy headers may name a request's source instead is lane P3-C's (`clientSourceKey`'s
//! header walk); until it is wired in the relay refuses to start with trusted proxies.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

/// The source key of an address.
pub fn addr_source_key(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let masked = u128::from(v6) & !((1u128 << 64) - 1);
                format!("{}/64", Ipv6Addr::from(masked))
            }
        },
    }
}

/// The source key of a peer (`sourceKey(r.RemoteAddr)`).
pub fn source_key(peer: SocketAddr) -> String {
    addr_source_key(peer.ip())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_an_ipv4_address_or_an_ipv6_slash_64() {
        let cases = [
            ("192.0.2.1:4000", "192.0.2.1"),
            ("[::ffff:192.0.2.1]:4000", "192.0.2.1"),
            ("[2001:db8:1:2::1]:4000", "2001:db8:1:2::/64"),
            ("[2001:db8:1:2:ffff::9]:4001", "2001:db8:1:2::/64"),
            ("[2001:db8:1:3::1]:4002", "2001:db8:1:3::/64"),
            ("[::1]:80", "::/64"),
            ("[fe80::1]:80", "fe80::/64"),
        ];
        for (addr, want) in cases {
            assert_eq!(source_key(addr.parse().unwrap()), want, "{addr}");
        }
    }
}
