//! The relay contract's limits, sizes and close codes (`pen/internal/relayserver/relayserver.go:28-69`,
//! `listen.go:7-15`), shared by every lane. Values the wire already defines come from `goat2-pen-proto`, so the
//! relay and the node cannot drift apart.
//!
//! Owner: P3-0, then the P3-A integrator.

use std::time::Duration;

use goat2_pen_proto::{challenge, wire};

/// The largest relay message either way (`MessageMax`, `wire.MaxRelayMessage`).
pub const MESSAGE_MAX: usize = wire::MAX_RELAY_MESSAGE;
/// The bytes a socket may have in flight before it must see an ACK (`SocketWindow`).
pub const SOCKET_WINDOW: usize = 4 << 20;
/// A session whose own unacknowledged or queued bytes stay within it is light; heavier ones share the rest of the
/// window (`LightSession`, `heavyFairShare`).
pub const LIGHT_SESSION: usize = 16 << 10;
/// The largest first message a client sends on a session (`FirstMessageMax`, contract "Sessions").
pub const FIRST_MESSAGE_MAX: usize = 4096;
/// What an uplink may hold past [`SOCKET_WINDOW`] for the relay's own frames (`RelayHeadroom`).
pub const RELAY_HEADROOM: usize = 64 << 10;
/// Pending (not yet answered) sessions per node (`PendingMax`).
pub const PENDING_MAX: usize = 128;
/// Active sessions per node (`ActiveMax`).
pub const ACTIVE_MAX: usize = 512;
/// The uplink challenge's length (`challengeLen`).
pub const CHALLENGE_LEN: usize = challenge::CHALLENGE_LEN;
/// An uplink's answer: signing key and Ed25519 signature (`answerLen`).
pub const ANSWER_LEN: usize = challenge::ANSWER_LEN;
/// What a socket's outbound queue may hold past the contract windows, for pongs (`queueSlack`).
pub const QUEUE_SLACK: usize = 64 << 10;
/// Pongs that may wait behind a slow write; more pings get no pong until it drains (`maxQueuedPongs`).
pub const MAX_QUEUED_PONGS: usize = 8;

/// The kernel send and receive buffer of each accepted connection (`SocketBuffer`, `listen.go:11`).
pub const SOCKET_BUFFER: usize = 64 << 10;
/// The cap on a request's headers (`MaxHeaderBytes`, `listen.go:15`).
pub const MAX_HEADER_BYTES: usize = 8 << 10;

/// The WebSocket close for a rejected Noise ephemeral (`closePolicyViolation`).
pub const CLOSE_POLICY_VIOLATION: u16 = 1008;
/// The relay's close for a message kind it does not take (`CodeUnsupported`).
pub const CODE_UNSUPPORTED: u16 = wire::close_code::UNSUPPORTED_DATA;
/// The relay's close for a message over its limit (`CodeTooBig`).
pub const CODE_TOO_BIG: u16 = wire::close_code::MESSAGE_TOO_BIG;
/// The close of an upgrade refused under memory pressure (`websocket.StatusTryAgainLater`, reason "busy",
/// `relayserver.go:679-683`).
pub const CODE_TRY_AGAIN_LATER: u16 = 1013;

/// What `/healthz` reports (`Version`).
pub const VERSION: &str = "pen-relay/1.0";
/// The `/healthz` body on the public and the admin listener (`relayserver.go:425-428,496-499`), served with
/// `content-type: application/json` and `cache-control: no-store`.
pub const HEALTHZ_BODY: &str = r#"{"ok":true,"version":"pen-relay/1.0"}"#;

/// The relay's timeouts (`Limits`). A zero field means the default, as in Go; [`Limits::resolved`] is what
/// `relayserver.New` fills in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// An uplink must answer the challenge within it.
    pub auth_timeout: Duration,
    /// A session must be answered within it.
    pub pending_timeout: Duration,
    /// A socket that moves nothing for it is closed.
    pub idle_timeout: Duration,
    /// Bounds one write and a closing handshake; a socket that stalls longer is dropped.
    pub write_timeout: Duration,
}

impl Limits {
    /// The contract's limits (`DefaultLimits`): 10 s auth, 10 s pending, 90 s idle, 10 s write.
    pub const DEFAULT: Limits = Limits {
        auth_timeout: Duration::from_secs(10),
        pending_timeout: Duration::from_secs(10),
        idle_timeout: Duration::from_secs(90),
        write_timeout: Duration::from_secs(10),
    };

    /// Every zero field replaced by its default (`relayserver.go:299-311`).
    pub fn resolved(self) -> Limits {
        let d = Limits::DEFAULT;
        let or = |v: Duration, d: Duration| if v.is_zero() { d } else { v };
        Limits {
            auth_timeout: or(self.auth_timeout, d.auth_timeout),
            pending_timeout: or(self.pending_timeout, d.pending_timeout),
            idle_timeout: or(self.idle_timeout, d.idle_timeout),
            write_timeout: or(self.write_timeout, d.write_timeout),
        }
    }
}

/// Go's `orDefault`: `v` when it is set (above zero), else `d`. Settings use it for "0 means the default".
pub const fn or_default(v: usize, d: usize) -> usize {
    if v > 0 { v } else { d }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_match_the_go_relay() {
        // relayserver.go:30-45 and listen.go:11-15.
        assert_eq!(MESSAGE_MAX, 1 << 20);
        assert_eq!(CHALLENGE_LEN, 32);
        assert_eq!(ANSWER_LEN, 96);
        assert_eq!((CODE_UNSUPPORTED, CODE_TOO_BIG), (1003, 1009));
        assert_eq!(
            HEALTHZ_BODY,
            format!(r#"{{"ok":true,"version":"{VERSION}"}}"#)
        );
    }

    #[test]
    fn zero_limits_resolve_to_the_contract_defaults() {
        assert_eq!(Limits::default().resolved(), Limits::DEFAULT);
        let set = Limits {
            idle_timeout: Duration::from_secs(5),
            ..Limits::default()
        };
        let got = set.resolved();
        assert_eq!(got.idle_timeout, Duration::from_secs(5));
        assert_eq!(got.auth_timeout, Duration::from_secs(10));
        assert_eq!(got.pending_timeout, Duration::from_secs(10));
        assert_eq!(got.write_timeout, Duration::from_secs(10));
    }

    #[test]
    fn or_default_keeps_a_set_value() {
        assert_eq!(or_default(0, 7), 7);
        assert_eq!(or_default(3, 7), 3);
    }
}
