//! Tailscale MagicDNS: name rules, Quad100 lookups with their own DNS message codec, pinned TCP/TLS dial.
//!
//! Owner: lane P1-E (discovery). Ports: `pen/internal/magicdns/magicdns.go`, `resolve.go`, `dial.go`.
//!
//! A MagicDNS name (`<node>.<tailnet>.ts.net`) is looked up only at Tailscale's own resolver (100.100.100.100,
//! "quad 100"), never through the system resolver, the hosts file or a search list, so the lookup never leaves the
//! tailnet's rules and nothing here changes the OS resolver. Every address in the answer must be in Tailscale's ranges
//! (100.64.0.0/10, fd7a:115c:a1e0::/48); one address outside them fails the whole lookup, which refuses DNS rebinding
//! to loopback, LAN or public addresses. The dial then goes to the checked IP literal, and a TLS dial keeps the
//! MagicDNS name as its SNI and certificate name.
//!
//! The ranges say an address is a tailnet address, not which node owns it: the session layer above (Noise, the code
//! join's SAS code, TLS) still authenticates the peer.

mod dial;
mod message;
mod name;
mod resolve;

pub use dial::{ConnectFn, DEFAULT_CONNECT_TIMEOUT, Dialer, LookupFn, Pinned};
pub use message::{CLASS_INET, TYPE_A, TYPE_AAAA, build_query, parse_answer};
pub use name::{
    QUAD100, SUFFIX, TAILNET_V4, TAILNET_V6, join_host_port, split_host_port, tailnet, valid_name,
};
pub use resolve::{DEFAULT_LOOKUP_TIMEOUT, DEFAULT_RETRY, Family, Resolver, family_of};

use std::net::IpAddr;

/// Why a MagicDNS name, lookup or dial failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A name that is not `<node>.<tailnet>.ts.net`, or an address that is not such a name and a port.
    #[error("not a MagicDNS name (<node>.<tailnet>.ts.net)")]
    InvalidName,
    /// An answer with an address outside Tailscale's ranges: the whole lookup is refused.
    #[error("MagicDNS answer outside the tailnet's address ranges: {0}")]
    NotTailnet(IpAddr),
    /// A name with no tailnet address.
    #[error("MagicDNS name has no tailnet address")]
    NotFound,
    /// The lookup did not finish within its timeout.
    #[error("magicdns: lookup timed out")]
    Timeout,
    /// A dial network other than `tcp`, `tcp4` and `tcp6`.
    #[error("magicdns: network {0:?} is not tcp, tcp4 or tcp6")]
    Network(String),
    /// A resolved address of the other family than the one asked for.
    #[error("magicdns: {0} is not of the family asked for")]
    Family(IpAddr),
    /// A pinned dial asked for another name or port than the one it was made for.
    #[error("magicdns: {0:?} is not the pinned address {1:?}")]
    NotPinned(String, String),
    /// A TLS config naming another server than the MagicDNS name dialed.
    #[error("magicdns: TLS server name {0:?} differs from {1:?}")]
    ServerName(String, String),
    /// A malformed, mismatched or failing answer from the resolver.
    #[error("magicdns: {0}")]
    Resolver(String),
    /// A socket error talking to the resolver (an ICMP refusal included); there is no fallback.
    #[error("magicdns: tailnet resolver: {0}")]
    Io(#[source] std::io::Error),
    /// Every resolved address refused or timed out.
    #[error("magicdns: dial: {}", join_errors(.0))]
    Dial(Vec<std::io::Error>),
    /// The TLS handshake failed.
    #[error("magicdns: TLS: {0}")]
    Tls(#[source] std::io::Error),
}

fn join_errors(errs: &[std::io::Error]) -> String {
    errs.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}
