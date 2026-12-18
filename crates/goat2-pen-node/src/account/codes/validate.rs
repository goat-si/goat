//! Code join endpoint and rendezvous label validation.

use std::net::{IpAddr, SocketAddr};

use goat2_pen_discovery::magicdns::{join_host_port, split_host_port};

/// `validateCodeJoinAddress`, pen/internal/daemon/codejoin.go:80-116.
pub(super) fn address(raw: &str, allow_loopback: bool) -> Result<String, &'static str> {
    let parsed = raw.parse::<SocketAddr>();
    if parsed.is_err() {
        if let Ok((name, port)) = split_host_port(raw) {
            return Ok(join_host_port(&name, port));
        }
        return Err("address must be an IP address and port, or a MagicDNS name and port");
    }
    let ap = parsed.expect("checked above");
    if ap.port() == 0 {
        return Err("address must be an IP address and port, or a MagicDNS name and port");
    }
    let ip = ap.ip();
    if raw.contains('%') {
        return Err("address must be on a private LAN or Tailscale network");
    }
    let private = match ip {
        IpAddr::V4(v) => v.is_private() || (u32::from(v) & 0xffc0_0000) == 0x6440_0000,
        IpAddr::V6(v) => v.to_ipv4_mapped().is_none() && (v.segments()[0] & 0xfe00) == 0xfc00,
    };
    if !private && !(allow_loopback && ip.is_loopback()) {
        return Err("address must be on a private LAN or Tailscale network");
    }
    Ok(ap.to_string())
}

/// `validRendezvousLabel`, pen/internal/daemon/codejoin_relay.go:51-62.
pub(super) fn rendezvous_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= 256 && label.bytes().all(|c| (0x21..0x7f).contains(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_join_addresses() {
        for input in [
            "10.1.2.3:80",
            "100.64.0.1:1",
            "100.127.255.255:443",
            "[fd00::1]:22",
        ] {
            assert_eq!(address(input, false).unwrap(), input);
        }
        assert_eq!(
            address("NODE.tail.ts.net:80", false).unwrap(),
            "node.tail.ts.net:80"
        );
        for input in [
            "127.0.0.1:80",
            "100.128.0.1:80",
            "169.254.1.1:80",
            "8.8.8.8:53",
            "[::ffff:10.0.0.1]:80",
        ] {
            assert!(address(input, false).is_err(), "{input}");
        }
        assert!(address("127.0.0.1:80", true).is_ok());
        assert!(address("10.0.0.1:0", false).is_err());
    }

    #[test]
    fn validates_rendezvous_labels() {
        assert!(rendezvous_label("tailnet:100.64.1.2"));
        assert!(rendezvous_label(&"x".repeat(256)));
        for input in ["", "has space", "é", "line\n"] {
            assert!(!rendezvous_label(input));
        }
        assert!(!rendezvous_label(&"x".repeat(257)));
    }
}
