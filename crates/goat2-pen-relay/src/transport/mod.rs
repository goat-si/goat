//! Transport: the listener caps, the HTTP side of every socket route and the WebSocket itself. hyper upgrades on
//! `/v1/node`, `/v1/client` and `/v2/tunnel` into tokio-tungstenite sockets with explicit message limits
//! ([`crate::contract::MESSAGE_MAX`]); the Host check against the public origin (421), per-source keys (an IPv4
//! address or an IPv6 /64, or a trusted proxy's forwarded address), the uplink challenge and its answer
//! (`goat2_pen_proto::challenge`), the read and write loops with their idle and write timers, `/healthz`, and
//! `Close`. The core implements [`crate::RelayService`] here and wires the other lanes in.
//!
//! Ports: `pen/internal/relayserver/relayserver.go` (`ServeHTTP` and the upgrade path, `hostMatches`,
//! `sourceKey`, `clientSourceKey`, `authenticate`, the socket loops, `Close`; rooms are in [`crate::room`] and
//! budgets in [`crate::budget`]), `listen.go` (`Listen`: caps counted from accept, fixed socket buffers), and
//! `noiseSessionKind` (`mempressure.go:61-63`, the Noise ephemeral check of `relayserver.go:1946`).
//!
//! Owner: lane P3-A (with `budget/` and `room/`), also the integrator of the crate root.
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").

use crate::contract::or_default;

mod admission;
mod dispatch;
mod http;
mod listen;
mod server;
mod socket;
mod source;
mod wiring;
mod ws_io;

pub use admission::{
    REASON_ENTITLEMENT_REQUIRED, REASON_NO_VERIFIER, entitlement_token, has_forbidden_auth_query,
    tunnel_subprotocols, valid_account_id,
};
pub use http::{decode_path, go_quote, query_get, query_pairs};
pub use listen::{CapAdmission, CapConn, CapListener};
pub use server::{Relay, Wiring};
pub use source::{addr_source_key, source_key};
pub use wiring::{CoreMeterState, CoreRelayFactory};
pub use ws_io::{READ_CHUNK, Read, WsConn, WsReader, close_payload, valid_wire_close_code};

/// Whether a client's first binary message is a Noise handshake whose bytes 1..33 are an X25519 ephemeral the relay
/// checks (`noiseSessionKind`, `mempressure.go:61-63`, used at `relayserver.go:1946`).
pub fn noise_session_kind(b: u8) -> bool {
    matches!(b, 0x01 | 0x03 | 0x04)
}

/// All sockets together (`DefaultMaxSockets`).
pub const DEFAULT_MAX_SOCKETS: usize = 4096;
/// One source's sockets (`DefaultMaxPerIP`).
pub const DEFAULT_MAX_PER_IP: usize = 1024;
/// One node id's unauthenticated uplinks (`DefaultMaxUnauthPerNode`).
pub const DEFAULT_MAX_UNAUTH_PER_NODE: usize = 4;

/// Public origin and socket caps (`PublicOrigin`, `MaxSockets`, `MaxPerIP`, `MaxUnauthPerNode`). Past a cap a
/// request gets HTTP 429.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransportConfig {
    /// The origin uplinks sign (`wss://host`); a request for any other Host gets 421. Empty only for loopback and
    /// tests, where the origin follows each request.
    pub public_origin: String,
    pub max_sockets: usize,
    pub max_per_ip: usize,
    pub max_unauth_per_node: usize,
}

impl TransportConfig {
    pub fn max_sockets(&self) -> usize {
        or_default(self.max_sockets, DEFAULT_MAX_SOCKETS)
    }

    pub fn max_per_ip(&self) -> usize {
        or_default(self.max_per_ip, DEFAULT_MAX_PER_IP)
    }

    pub fn max_unauth_per_node(&self) -> usize {
        or_default(self.max_unauth_per_node, DEFAULT_MAX_UNAUTH_PER_NODE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_default_as_go() {
        let zero = TransportConfig::default();
        assert_eq!(
            (
                zero.max_sockets(),
                zero.max_per_ip(),
                zero.max_unauth_per_node()
            ),
            (4096, 1024, 4)
        );
        let set = TransportConfig {
            max_sockets: 10,
            max_per_ip: 2,
            max_unauth_per_node: 1,
            ..TransportConfig::default()
        };
        assert_eq!(
            (
                set.max_sockets(),
                set.max_per_ip(),
                set.max_unauth_per_node()
            ),
            (10, 2, 1)
        );
    }
}
