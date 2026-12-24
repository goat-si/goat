//! Rooms: one per node id, holding its uplink and its client sessions. SID allocation, pending and active limits,
//! eviction, cumulative ACK accounting (`goat2_pen_proto::wire` ACK rules,
//! 4402 on a bad ACK), the fair share of an uplink's window between sessions, `DropUplink`, `Online`, `Rooms`.
//!
//! Ports: the room and session parts of `pen/internal/relayserver/relayserver.go` (`room`, `sock`, `reserve`,
//! `evict`, `heavyFairShare`, the uplink frame handlers).
//!
//! Owner: lane P3-A.
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").

use crate::contract::{ACTIVE_MAX, PENDING_MAX, or_default};

mod forward;
mod policy_ops;
mod sock;
mod state;
mod tunnel_host;
mod webhook;

pub use sock::{Sock, SockId};
pub use state::{
    CLOSE_FRAME_WIRE, Member, Room, RoomEnv, RoomHost, RoomState, SESSION_FRAME_WIRE,
    heavy_fair_share, sendable,
};

/// Sessions per node (`MaxActivePerNode`, `MaxPendingPerNode`; 0 means [`ACTIVE_MAX`] and [`PENDING_MAX`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomConfig {
    pub max_active_per_node: usize,
    pub max_pending_per_node: usize,
}

impl RoomConfig {
    pub fn max_active_per_node(&self) -> usize {
        or_default(self.max_active_per_node, ACTIVE_MAX)
    }

    pub fn max_pending_per_node(&self) -> usize {
        or_default(self.max_pending_per_node, PENDING_MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_node_limits_default_to_the_contract() {
        let zero = RoomConfig::default();
        assert_eq!(
            (zero.max_active_per_node(), zero.max_pending_per_node()),
            (512, 128)
        );
        let set = RoomConfig {
            max_active_per_node: 600,
            max_pending_per_node: 4,
        };
        assert_eq!(
            (set.max_active_per_node(), set.max_pending_per_node()),
            (600, 4)
        );
    }
}
