//! Source caps and budgets group IPv6 by /64 to cover one host's addresses. Count mapped IPv4 as IPv4
//! (`relayserver.go:313-357`).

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
