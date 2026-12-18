//! `/v2/tunnel/<nodeId>`: many logical streams over one WebSocket. SID remapping between the tunnel's client SIDs
//! and room SIDs (`goat2_pen_proto::wire` v2 tunnel helpers), the OPEN bucket (burst 128, 64/s), the rejected-open
//! bucket (burst 16, 1/s) past which the tunnel closes 4429, per-stream refusal, stream and tunnel teardown, and the
//! streams' traffic tallies. Its sockets are rooms' members (P3-A); the ticket and `pen-v2` subprotocol checks of
//! the upgrade are P3-C's.
//!
//! Ports: `pen/internal/relayserver/tunnel.go` and the tunnel branches of `relayserver.go` and `outq.go`
//! (`offerTunnelFrame`, `offerTunnelFrameWith`, `outq.go:284-298`; the queue itself is P3-A's).
//!
//! Owner: lane P3-B.
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").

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
}
