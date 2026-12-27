//! The port of a server: found from its key, so that the same server gets the same address each time.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

const FIRST: u16 = 19_000;
const COUNT: u16 = 10_000;
/// A listener on this machine answers at once.
const PROBE: Duration = Duration::from_millis(100);

/// The ports to try for a key, best first.
pub(super) fn candidates(dedup_key: &str) -> impl Iterator<Item = u16> {
    let start = u16::try_from(fnv1a64(dedup_key.as_bytes()) % u64::from(COUNT)).unwrap_or(0);
    (0..COUNT).map(move |step| FIRST + (start + step) % COUNT)
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Under the spawn lock: on macOS a program that is started at the same moment would else inherit the socket and keep the
/// port for its whole life.
pub(super) fn listen(address: SocketAddr) -> std::io::Result<TcpListener> {
    goat2_engine_api::spawn_guard::create_locked(|| TcpListener::bind(address))
}

/// Nobody listens on it. Whoever does is left alone.
pub(super) fn is_free(port: u16) -> bool {
    let answers = |ip: IpAddr| TcpStream::connect_timeout(&(ip, port).into(), PROBE).is_ok();
    // Some systems allow this bind beside a listener on every address. The connections find that one.
    listen((Ipv4Addr::LOCALHOST, port).into()).is_ok()
        && !answers(Ipv4Addr::LOCALHOST.into())
        && !answers(Ipv6Addr::LOCALHOST.into())
}

pub(super) fn url(port: u16) -> String {
    url_of((Ipv4Addr::LOCALHOST, port).into())
}

pub(super) fn url_of(address: SocketAddr) -> String {
    format!("http://{address}/")
}

/// The address to open: the server's own port first, and 127.0.0.1 before [::1]. Many programs listen on only one of them.
pub(super) fn best(listeners: &[SocketAddr], own: u16) -> Option<SocketAddr> {
    let rank = |address: &&SocketAddr| (address.port() != own, address.port(), address.is_ipv6());
    listeners.iter().min_by_key(rank).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_always_gives_the_same_ports_in_range() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        let ports: Vec<u16> = candidates("key").collect();
        assert_eq!(ports, candidates("key").collect::<Vec<_>>());
        assert_eq!(u64::from(ports[0]), 19_000 + fnv1a64(b"key") % 10_000);
        assert!(ports.iter().all(|port| (19_000..=28_999).contains(port)));
        assert_eq!(
            ports.iter().collect::<std::collections::HashSet<_>>().len(),
            10_000
        );
    }

    #[test]
    fn the_own_port_and_ipv4_come_first() {
        let all: Vec<SocketAddr> = ["[::1]:9", "127.0.0.1:8", "[::1]:7", "127.0.0.1:9"]
            .map(|address| address.parse().unwrap())
            .into();
        assert_eq!(best(&all, 9), Some(all[3]));
        assert_eq!(best(&all[..3], 9), Some(all[0]));
        assert_eq!(best(&all, 5), Some(all[2]));
        assert_eq!(best(&[], 5), None);
        assert_eq!(url_of(all[0]), "http://[::1]:9/");
        assert_eq!(url(9), "http://127.0.0.1:9/");
    }

    #[test]
    fn a_port_with_a_listener_is_not_free() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(!is_free(port));
        drop(listener);
        assert!(is_free(port));
    }
}
