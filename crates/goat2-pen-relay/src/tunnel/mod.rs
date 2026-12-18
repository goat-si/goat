//! `/v2/tunnel/<nodeId>`: many logical streams over one WebSocket. SID remapping between the tunnel's client SIDs
//! and room SIDs (`goat2_pen_proto::wire` v2 tunnel helpers), the OPEN bucket (burst 128, 64/s), the rejected-open
//! bucket (burst 16, 1/s) past which the tunnel closes 4429, per-stream refusal, stream and tunnel teardown, and the
//! streams' traffic tallies. Its sockets are rooms' members (P3-A); the ticket and `pen-v2` subprotocol checks of
//! the upgrade are P3-C's.
//!
//! Ports: `pen/internal/relayserver/tunnel.go` and the tunnel branches of `relayserver.go` and `outq.go`
//! (`offerTunnelFrame`, `offerTunnelFrameWith`, `outq.go:284-298`; the queue itself is P3-A's).
//!
//! The files:
//!
//! - [`bucket`]: Go's `tokenBucket`, for the OPEN and rejected-open buckets.
//! - [`frame`]: the client's frames as `onTunnelFrame` decodes them, `sendable` and the uplink's close code, the
//!   frames toward the tunnel and the uplink, and the DATA frame layout the tunnel's queue builds.
//! - [`state`]: what a tunnel socket holds beyond any socket ([`Tunnel`]: streams by client SID, both buckets,
//!   the CLOSE reservations).
//! - [`ladder`]: the tunnel's paths through the room in Go's order (accept, frames, open, refusal, stream and tunnel
//!   teardown, forwarding, the client going away), over [`TunnelRoom`], which P3-A's room core implements under the
//!   room's lock. Each [`TunnelRoom`] method is one step Go takes on room, queue, budget, metering or traffic state.
//!
//! Owner: lane P3-B.
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").

pub mod bucket;
pub mod frame;
pub mod ladder;
pub mod state;

pub use bucket::TokenBucket;
pub use frame::{CLOSE_FRAME_WIRE, Inbound, SESSION_FRAME_WIRE};
pub use ladder::{
    EndedBy, GOING_AWAY, Offered, TunnelRoom, accept, close, close_sock, close_stream,
    close_stream_as, close_with_uplink_code, end_stream, fail, forward, note_going_away, on_frame,
    open_stream, peer_gone, uplink_dropped,
};
pub use state::{Stream, Tunnel};

use crate::contract::{ACTIVE_MAX, or_default};
use crate::room::RoomConfig;

/// Concurrent streams per tunnel socket, unless the per-node active cap is higher (`DefaultMaxTunnelStreams`).
pub const DEFAULT_MAX_TUNNEL_STREAMS: usize = ACTIVE_MAX;
/// Burst of rejected or self-evicted opens per tunnel before it closes 4429 (`DefaultMaxTunnelRejectedOpens`).
pub const DEFAULT_MAX_TUNNEL_REJECTED_OPENS: usize = 16;
/// Refill of the rejected-open bucket, per second (`DefaultTunnelRejectedOpensPerSec`).
pub const DEFAULT_TUNNEL_REJECTED_OPENS_PER_SEC: f64 = 1.0;
/// OPEN frames per second and burst per tunnel socket (`DefaultTunnelOpensPerSec`, `DefaultTunnelOpenBurst`).
pub const DEFAULT_TUNNEL_OPENS_PER_SEC: f64 = 64.0;
pub const DEFAULT_TUNNEL_OPEN_BURST: f64 = 128.0;

/// `EnableV2Tunnel`, `MaxTunnelStreams`, `MaxTunnelRejectedOpens`, `TunnelOpensPerSec`, `TunnelOpenBurst`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TunnelConfig {
    /// Off: `/v2/tunnel/` answers 404.
    pub enable_v2: bool,
    pub max_streams: usize,
    pub max_rejected_opens: usize,
    pub opens_per_sec: f64,
    pub open_burst: f64,
}

impl TunnelConfig {
    /// `maxTunnelStreams`: the setting, else the larger of the default and the per-node active cap.
    pub fn max_streams(&self, room: &RoomConfig) -> usize {
        if self.max_streams > 0 {
            return self.max_streams;
        }
        DEFAULT_MAX_TUNNEL_STREAMS.max(room.max_active_per_node())
    }

    pub fn max_rejected_opens(&self) -> usize {
        or_default(self.max_rejected_opens, DEFAULT_MAX_TUNNEL_REJECTED_OPENS)
    }

    /// `tunnelOpenRate`: the OPEN bucket's rate and burst; a value at or below zero means the default.
    pub fn open_rate(&self) -> (f64, f64) {
        let rate = if self.opens_per_sec > 0.0 {
            self.opens_per_sec
        } else {
            DEFAULT_TUNNEL_OPENS_PER_SEC
        };
        let burst = if self.open_burst > 0.0 {
            self.open_burst
        } else {
            DEFAULT_TUNNEL_OPEN_BURST
        };
        (rate, burst)
    }

    /// Every tunnel setting resolved with Go's defaults; Go reads them from `Server` on each call, so the room asks
    /// for them each time ([`TunnelRoom::limits`]).
    pub fn limits(&self, room: &RoomConfig) -> TunnelLimits {
        let (opens_per_sec, open_burst) = self.open_rate();
        TunnelLimits {
            max_streams: self.max_streams(room),
            max_rejected_opens: self.max_rejected_opens(),
            opens_per_sec,
            open_burst,
        }
    }
}

/// The resolved tunnel settings the tunnel paths read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TunnelLimits {
    /// Concurrent streams per tunnel (`maxTunnelStreams`).
    pub max_streams: usize,
    /// The rejected-open bucket's burst (`maxTunnelRejectedOpens`); it refills at
    /// [`DEFAULT_TUNNEL_REJECTED_OPENS_PER_SEC`].
    pub max_rejected_opens: usize,
    /// The OPEN bucket's rate and burst (`tunnelOpenRate`).
    pub opens_per_sec: f64,
    pub open_burst: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_cap_follows_the_per_node_active_cap_unless_set() {
        let t = TunnelConfig::default();
        assert_eq!(t.max_streams(&RoomConfig::default()), 512);
        let wide = RoomConfig {
            max_active_per_node: 1000,
            ..RoomConfig::default()
        };
        assert_eq!(t.max_streams(&wide), 1000);
        let narrow = RoomConfig {
            max_active_per_node: 10,
            ..RoomConfig::default()
        };
        assert_eq!(t.max_streams(&narrow), 512);
        let set = TunnelConfig {
            max_streams: 7,
            ..TunnelConfig::default()
        };
        assert_eq!(set.max_streams(&wide), 7);
    }

    #[test]
    fn open_buckets_default_as_go() {
        let t = TunnelConfig::default();
        assert_eq!(t.max_rejected_opens(), 16);
        assert_eq!(t.open_rate(), (64.0, 128.0));
        let set = TunnelConfig {
            opens_per_sec: 2.0,
            open_burst: -1.0,
            max_rejected_opens: 3,
            ..TunnelConfig::default()
        };
        assert_eq!(set.open_rate(), (2.0, 128.0));
        assert_eq!(set.max_rejected_opens(), 3);
    }

    #[test]
    fn limits_resolve_every_setting() {
        let room = RoomConfig::default();
        assert_eq!(
            TunnelConfig::default().limits(&room),
            TunnelLimits {
                max_streams: 512,
                max_rejected_opens: 16,
                opens_per_sec: 64.0,
                open_burst: 128.0,
            }
        );
        let set = TunnelConfig {
            enable_v2: true,
            max_streams: 2,
            max_rejected_opens: 3,
            opens_per_sec: 5.0,
            open_burst: 6.0,
        };
        assert_eq!(
            set.limits(&room),
            TunnelLimits {
                max_streams: 2,
                max_rejected_opens: 3,
                opens_per_sec: 5.0,
                open_burst: 6.0,
            }
        );
    }
}
