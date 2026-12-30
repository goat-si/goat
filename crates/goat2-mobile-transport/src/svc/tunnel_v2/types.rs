use std::time::Duration;

use thiserror::Error;

use crate::liveness::Liveness;
use crate::pen::wire::{
    DIAL_RACE_TIMEOUT, HEADER_LEN, INBOUND_SILENCE_WATCHDOG, MAX_RELAY_MESSAGE, PING_INTERVAL,
    TUNNEL_IDLE_CLOSE,
};

/// Largest payload of one session message (a Noise record, or one write of [super::RelayIo]).
pub const MAX_SESSION_MESSAGE: usize = MAX_RELAY_MESSAGE - HEADER_LEN;
/// Sessions one tunnel carries at most (the relay's default stream cap per tunnel); a full tunnel takes no new session
/// and the next dial opens another tunnel.
pub const MAX_TUNNEL_SESSIONS: usize = 256;

/// Timing of the tunnel client (Go parity defaults).
#[derive(Debug, Clone)]
pub struct TunnelConfig {
    /// How long a tunnel without sessions stays open (Go `TunnelIdleClose`).
    pub idle_close: Duration,
    /// How long a relay that refused a tunnel is not probed again (Go `TunnelUnsupportedFor`).
    pub unsupported_for: Duration,
    /// Bound of a probe: the upgrade and its pong.
    pub probe_timeout: Duration,
    /// Bound of a shared tunnel's upgrade and of a v1 socket's upgrade.
    pub upgrade_timeout: Duration,
    /// Bound of one write; a stalled write fails every session of the socket with 4408.
    pub write_timeout: Duration,
    /// A tunnel silent this long takes no new session (Go `tunnelStaleAfter`).
    pub stale_after: Duration,
    /// Wall-minus-monotonic gap that marks a device sleep (Go `tunnelSleepGap`).
    pub sleep_gap: Duration,
    /// When a probe failed without a refusal (unreachable, node offline), the next probe waits this long.
    pub retry_after_failure: Duration,
    /// Text `ping` interval on every socket.
    pub ping_interval: Duration,
    /// A socket that receives nothing for this long ends with 4408.
    pub inbound_silence: Duration,
    /// Tells every socket when the app is in the foreground (shorter times) and when to check at once.
    pub liveness: Liveness,
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            idle_close: TUNNEL_IDLE_CLOSE,
            unsupported_for: Duration::from_secs(3600),
            probe_timeout: DIAL_RACE_TIMEOUT,
            upgrade_timeout: DIAL_RACE_TIMEOUT,
            write_timeout: Duration::from_secs(10),
            stale_after: PING_INTERVAL + Duration::from_secs(15),
            sleep_gap: Duration::from_secs(2),
            retry_after_failure: PING_INTERVAL,
            ping_interval: PING_INTERVAL,
            inbound_silence: INBOUND_SILENCE_WATCHDOG,
            liveness: Liveness::process(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TunnelError {
    /// The relay is not known to offer a tunnel (the caller takes a v1 socket).
    #[error("tunnel: the relay offers no multiplexed tunnel")]
    Unsupported,
    /// The session ended with this close code (the node's, the relay's, or 1006 when the socket dropped).
    #[error("tunnel: session closed ({0})")]
    Closed(u16),
    #[error("tunnel: canceled")]
    Canceled,
    #[error("tunnel: message exceeds {MAX_SESSION_MESSAGE} bytes")]
    MessageTooLarge,
    #[error("tunnel: {0}")]
    Transport(String),
}

impl TunnelError {
    pub fn close_code(&self) -> Option<u16> {
        match self {
            Self::Closed(code) => Some(*code),
            _ => None,
        }
    }
}

/// What a probe learned about a relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// The relay upgraded and answered `ping` with `pong`: later dials open tunnel sessions.
    Supported,
    /// The relay refused the upgrade (404 while its switch is off) or did not answer the ping.
    Unsupported,
    /// The relay offers tunnels but the node has no uplink there (closed 4404).
    Offline,
    /// The relay could not be reached, or refused for a transient reason (401, 403, 429).
    Unreachable,
}

/// Counters of real socket upgrades and tunnel sessions (for tests and diagnostics).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TunnelStats {
    /// `/v2/tunnel` WebSocket upgrades that succeeded.
    pub tunnel_upgrades: u64,
    /// `/v1/client` WebSocket upgrades that succeeded.
    pub socket_upgrades: u64,
    /// Sessions opened on tunnels (OPEN frames sent).
    pub tunnel_sessions: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProbeFail {
    Refused,
    Offline,
    Unreachable,
}
