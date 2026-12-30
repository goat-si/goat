//! One room per node shares its uplink window among sessions (`pen/internal/relayserver/relayserver.go`).
//! Invalid cumulative ACKs close with 4402.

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
    use std::io;
    use std::sync::{Arc, Weak};
    use std::time::{Duration, Instant, SystemTime};

    use super::*;
    use crate::accounting::{
        Account, Meter, MeterBook, Quota, QuotaBook, RoomBilling, RoomId, Traffic,
    };
    use crate::budget::{Budget, BudgetConfig, OutQueue, Pool, Shares, WriteFuture, WsWriter};
    use crate::policy::core::PolicyHandles;
    use crate::policy::{Entitlement, Policy, PolicyConfig};
    use crate::{Limits, NoHooks, Role, SystemClock};

    struct Sink;
    impl WsWriter for Sink {
        fn write(&mut self, _: bool, _: Box<[u8]>) -> WriteFuture<'_, io::Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn close(&mut self, _: u16) -> WriteFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    struct NoHost;
    impl RoomHost for NoHost {
        fn on_uplink_authed(&self, _: &Sock, _: &mut RoomBilling, _: Option<&Entitlement>) {}
        fn swap_uplink_entitlement(
            &self,
            _: &Sock,
            _: &mut RoomBilling,
            _: Entitlement,
        ) -> Option<Arc<Entitlement>> {
            None
        }
        fn start_traffic(&self) {}
        fn next_stream_id(&self) -> SockId {
            0
        }
        fn over_cap_siblings(&self, _: &Arc<Account>, _: RoomId) {}
    }

    fn quiet_room() -> Arc<Room> {
        let clock = Arc::new(SystemClock);
        let env = RoomEnv {
            limits: Limits::DEFAULT,
            caps: RoomConfig::default(),
            tunnel: Default::default(),
            hooks: Arc::new(NoHooks),
            policy: Arc::new(Policy::new(
                PolicyConfig::default(),
                false,
                clock.clone(),
                PolicyHandles::default(),
            )),
            meter: Arc::new(MeterBook::new(Meter::default(), clock.clone(), 0)),
            quota: Arc::new(QuotaBook::new(Quota::default(), None, clock.clone(), 0)),
            traffic: Traffic::new(clock.clone()),
            traffic_enabled: false,
            traffic_nodes: Default::default(),
            clock,
            custom_clock: false,
            boot_mono: Instant::now(),
            boot_wall: SystemTime::UNIX_EPOCH,
            webhooks: None,
        };
        let host = Weak::<NoHost>::new();
        let billing = RoomBilling::new(1, "node");
        Arc::new(Room::new(1, "node".into(), billing, Arc::new(env), host))
    }

    async fn pass(secs: u64) {
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(secs)).await;
        tokio::task::yield_now().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_timer_past_its_abort_spares_a_refreshed_socket() {
        let room = quiet_room();
        let source = Shares::default().acquire("ip");
        let budget = Budget::new(Arc::new(Pool::new(&BudgetConfig::default())), source);
        let sock = Arc::new(Sock::new(
            7,
            "node".into(),
            "ip".into(),
            Role::Node,
            false,
            budget,
            Default::default(),
            None,
            None,
        ));
        let abort = Arc::clone(&sock.abort);
        let out = OutQueue::start(Box::new(Sink), abort, Duration::from_secs(10), None, None);
        room.join(sock, out);
        room.arm_idle(&mut room.lock(), 7);
        // Detached, the first timer runs like one that already waits for the room lock when a ping aborts it.
        drop(room.lock().members.get_mut(&7).and_then(|m| m.idle.take()));
        pass(45).await;
        room.arm_idle(&mut room.lock(), 7);
        pass(46).await;
        assert!(!room.lock().closed(7), "the first deadline is void");
        pass(45).await;
        assert!(room.lock().closed(7), "the second one still counts");
    }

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
