//! The port the outgoing sessions of `service.dial*`, `pipe` and `forward` run over, and the texts that name a
//! session's path and explain a failed one.
//!
//! Opening a session to a member (the Noise initiator over the path race, Go's `openMemberPathsFallback` in
//! `pen/internal/daemon/push.go:229-273` and `race.go`) is lane P2-D's. This lane needs only "race these candidates
//! for this payload and give me the confirmed session", so it states that as [`SessionOpener`]; P2-D implements it,
//! and the integrator hands it to [`super::ServicesLane::with_opener`] and to the CLI verbs. The texts are Go's:
//! `PathLine`, `relayLabel`, `DirectClass`, `directURLs` and `dialable` (`servicedial.go:269-306`,
//! `addrs.go:256-310`), `dialErr` (`servicedial.go:314-329`) and the CLI's `openErr` / `openServiceErr`
//! (`pen/internal/cli/pipe.go:60-97`).
//!
//! Owner: lane P2-E (services).

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;

use goat2_pen_net::conn::Link;
use goat2_pen_net::direct::DIRECT_LABEL;
use goat2_pen_proto::mesh::view::Member;
use goat2_pen_proto::tokens::gourl;
use goat2_pen_proto::wire::close_code;

/// What a session carries (Go's `session.Payload` stream kinds `service` and `tcp`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A registered service by name.
    Service(String),
    /// A loopback TCP port on the member.
    Tcp(u16),
}

/// One session to open: the member, the payload, and the candidates to race in Go's order (direct first, then the
/// caller's relays, then fallback relays). Every list may be empty; an empty plan is the opener's "no paths".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub node_id: String,
    pub noise_pub: String,
    pub target: Target,
    /// Direct candidates (`ws://<ip:port>`, [`direct_urls`]).
    pub direct: Vec<String>,
    /// The caller's relays.
    pub relays: Vec<String>,
    /// Fallback relays (`relayPlan().fallback`).
    pub fallback: Vec<String>,
}

/// A confirmed session.
pub struct Opened {
    /// The session's stream link (records are `goat2_pen_net::splice`'s).
    pub link: Arc<dyn Link>,
    /// The path label: the relay URL, or [`DIRECT_LABEL`].
    pub used: String,
    /// The URL that won (the direct candidate's own URL for a direct win).
    pub winner: String,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened")
            .field("used", &self.used)
            .field("winner", &self.winner)
            .finish_non_exhaustive()
    }
}

/// A session that did not open: its close code (0 when none, Go's `relay.CodeOf`) and its error text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFailure {
    pub code: u16,
    pub error: String,
}

/// An opener's future.
pub type OpenFuture = Pin<Box<dyn Future<Output = Result<Opened, OpenFailure>> + Send + 'static>>;

/// Opens outgoing sessions (lane P2-D). Dropping the future cancels the race.
pub trait SessionOpener: Send + Sync {
    fn open(&self, request: OpenRequest) -> OpenFuture;

    /// Opens a session, optionally using `OfflineMemory` fast-fail (`Mode::Any` daemon service
    /// dials only; never `Mode::Direct`, `Mode::Primary`, pushes, or joins).
    fn open_with_offline(&self, request: OpenRequest, _use_offline_memory: bool) -> OpenFuture {
        self.open(request)
    }
}

/// `mesh.ValidAddr`: an `ip:port` in canonical form, port not 0, no zone, no IPv4-mapped IPv6.
fn valid_addr(s: &str) -> Option<SocketAddr> {
    let a: SocketAddr = s.parse().ok()?;
    if a.port() == 0 {
        return None;
    }
    if let SocketAddr::V6(v6) = a
        && (v6.scope_id() != 0 || v6.ip().to_ipv4_mapped().is_some())
    {
        return None;
    }
    (a.to_string() == s).then_some(a)
}

/// `dialable`: never unspecified, link-local unicast or any multicast; loopback only when `loopback` (Go's
/// `dialLoopback`, a test switch).
fn dialable(ip: IpAddr, loopback: bool) -> bool {
    if ip.is_loopback() {
        return loopback;
    }
    let link_local = match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unicast_link_local(),
    };
    !ip.is_unspecified() && !link_local && !ip.is_multicast()
}

/// `directURLs`: the member's dialable published addresses as `ws://` URLs.
pub fn direct_urls(m: &Member, loopback: bool) -> Vec<String> {
    m.addrs
        .iter()
        .flatten()
        .filter(|a| valid_addr(a).is_some_and(|sa| dialable(sa.ip(), loopback)))
        .map(|a| format!("ws://{a}"))
        .collect()
}

/// `DirectClass`: `tailscale`, `lan` (private, link-local, loopback) or `other`.
pub fn direct_class(u: &str) -> &'static str {
    let Ok(a) = u.strip_prefix("ws://").unwrap_or(u).parse::<SocketAddr>() else {
        return "other";
    };
    let ip = match a.ip() {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    };
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if o[0] == 100 && (o[1] & 0xc0) == 64 {
                "tailscale"
            } else if v4.is_private() || v4.is_link_local() || v4.is_loopback() {
                "lan"
            } else {
                "other"
            }
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            if s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0 {
                "tailscale"
            } else if v6.is_unique_local() || v6.is_unicast_link_local() || v6.is_loopback() {
                "lan"
            } else {
                "other"
            }
        }
    }
}

/// Go's `shouldEscape` for the two modes a label uses (`encodeHost`, `encodePath`).
fn should_escape(c: u8, host: bool) -> bool {
    if c.is_ascii_alphanumeric() {
        return false;
    }
    if host && b"!$&'()*+,;=:[]<>\"".contains(&c) {
        return false;
    }
    match c {
        b'-' | b'_' | b'.' | b'~' => false,
        b'$' | b'&' | b'+' | b',' | b'/' | b':' | b';' | b'=' | b'?' | b'@' => !host && c == b'?',
        _ => true,
    }
}

fn escape(s: &[u8], host: bool, out: &mut String) {
    for &c in s {
        if should_escape(c, host) && !(host && c >= 0x80) {
            out.push_str(&format!("%{c:02X}"));
        } else {
            out.push(char::from(c));
        }
    }
}

/// `relayLabel`: the relay URL with only scheme, host, port and path (never userinfo, query or fragment); "" when it
/// does not parse, has no scheme or host, is over 512 bytes, or holds a space or a control character.
pub fn relay_label(raw: &str) -> String {
    let Ok(u) = gourl::parse(raw.as_bytes()) else {
        return String::new();
    };
    if u.scheme.is_empty() || u.host.is_empty() {
        return String::new();
    }
    let mut label = String::from_utf8_lossy(&u.scheme).into_owned();
    label.push_str("://");
    escape(&u.host, true, &mut label);
    if !u.path.is_empty() && u.path[0] != b'/' {
        label.push('/');
    }
    escape(&u.path, false, &mut label);
    if label.len() > 512 || label.chars().any(|c| c <= ' ' || c == '\u{7f}') || !label.is_ascii() {
        return String::new();
    }
    label
}

/// `PathLine` (no LF): `pen-path v1 direct <class>` or `pen-path v1 relay [<label>]`.
pub fn path_line(used: &str, winner: &str) -> String {
    if used == DIRECT_LABEL {
        return format!("pen-path v1 direct {}", direct_class(winner));
    }
    match relay_label(used) {
        l if l.is_empty() => "pen-path v1 relay".to_owned(),
        l => format!("pen-path v1 relay {l}"),
    }
}

/// `dialErr`: a failed `service.dial*` as the exact pipe explains its first attempt.
pub fn dial_error(f: &OpenFailure, m: &Member, service: &str) -> String {
    match f.code {
        close_code::NOT_ADMITTED => format!(
            "{} has Pen older than 1.2, or does not count this machine as a member (4401)",
            m.name
        ),
        close_code::CAPS => format!(
            "{} is busy (relay or direct session limit reached) (4429)",
            m.name
        ),
        close_code::OFFLINE => format!("{} is offline", m.name),
        close_code::CRYPTO => format!("handshake with {} failed (4400)", m.name),
        close_code::TIMEOUT => format!("{} timed out", m.name),
        _ => format!("{} @{service}: {}", m.name, f.error),
    }
}

/// The CLI's `openErr`: a failed tcp stream, `confirmed` once the session had opened.
pub fn open_error(code: u16, error: &str, m: &Member, port: u16, confirmed: bool) -> String {
    match code {
        close_code::OFFLINE if confirmed => format!("{} refused port {port}", m.name),
        close_code::OFFLINE => format!("{} is offline", m.name),
        close_code::NOT_ADMITTED => {
            format!("{} did not admit this node (is it still a member?)", m.name)
        }
        close_code::CRYPTO => format!("handshake with {} failed (4400)", m.name),
        close_code::TIMEOUT => format!("{} timed out", m.name),
        _ => error.to_owned(),
    }
}

/// The CLI's `openServiceErr`: a failed service stream.
pub fn open_service_error(
    code: u16,
    error: &str,
    m: &Member,
    service: &str,
    confirmed: bool,
) -> String {
    match code {
        close_code::NOT_ADMITTED if !confirmed => {
            return format!(
                "{} has Pen older than 1.2, or does not count this machine as a member (4401)",
                m.name
            );
        }
        close_code::OFFLINE if confirmed => {
            return format!(
                "{} has no program serving {service}, or could not deliver to it (4404)",
                m.name
            );
        }
        close_code::CAPS if confirmed => {
            return format!(
                "{} is busy delivering other streams to {service} (4429)",
                m.name
            );
        }
        close_code::CAPS => {
            return format!(
                "{} is busy (relay or direct session limit reached) (4429)",
                m.name
            );
        }
        _ => {}
    }
    open_error(code, error, m, 0, confirmed)
}

/// `onPath`: a close code read on a direct path is not authenticated, and the text says so.
pub fn on_path(used: &str, code: u16, shown: String) -> String {
    if used == DIRECT_LABEL && code != 0 {
        format!("{shown} (a close code on the direct path, which does not authenticate them)")
    } else {
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_lines_as_go_writes_them() {
        assert_eq!(
            path_line("direct", "ws://100.101.1.2:7"),
            "pen-path v1 direct tailscale"
        );
        assert_eq!(
            path_line("direct", "ws://192.168.1.2:7"),
            "pen-path v1 direct lan"
        );
        assert_eq!(
            path_line("direct", "ws://[fd7a:115c:a1e0::1]:7"),
            "pen-path v1 direct tailscale"
        );
        assert_eq!(
            path_line("direct", "ws://8.8.8.8:7"),
            "pen-path v1 direct other"
        );
        assert_eq!(path_line("direct", "nonsense"), "pen-path v1 direct other");
        assert_eq!(
            path_line("wss://u:p@relay.example:443/v1?tok=1#f", ""),
            "pen-path v1 relay wss://relay.example:443/v1"
        );
        assert_eq!(
            path_line("wss://relay.example/a b", ""),
            "pen-path v1 relay wss://relay.example/a%20b"
        );
        assert_eq!(path_line("not a url", ""), "pen-path v1 relay");
        assert_eq!(path_line("", ""), "pen-path v1 relay");
    }

    #[test]
    fn direct_candidates_are_dialable_canonical_addresses() {
        let m = Member {
            addrs: Some(vec![
                "192.168.1.2:4000".into(),
                "127.0.0.1:4000".into(),
                "169.254.1.1:4000".into(),
                "0.0.0.0:4000".into(),
                "192.168.1.3:0".into(),
                "[::ffff:1.2.3.4]:1".into(),
                "[fd00::1]:4000".into(),
                "192.168.001.2:4000".into(),
            ]),
            ..Member::default()
        };
        assert_eq!(
            direct_urls(&m, false),
            vec!["ws://192.168.1.2:4000", "ws://[fd00::1]:4000"]
        );
        assert_eq!(direct_urls(&m, true).len(), 3);
    }
}
