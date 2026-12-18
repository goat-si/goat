//! P2-F: the LAN advice counts a relay uplink that came up and dropped before the advice ever looked (Go latches it at
//! the transition, `pen/internal/daemon/daemon.go:1012-1025`): the first advice is "off", never "lan", even though the
//! node is meant to be reached. The host keeps the first advice as the person's setting.
#![cfg(unix)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use goat2_pen_node::discovery::{DiscoveryLane, DiscoveryOptions, MdnsMode};
use goat2_pen_node::runtime::ports::{LinkDriver, ReachPolicy, RelayPlan};
use goat2_pen_node::{Core, Install, Lane, StopReason};
use goat2_pen_proto::wire::ChannelTag;

/// A link driver whose uplink is up for an instant at the start: up, then connecting, before any task runs.
struct Pulse;

impl LinkDriver for Pulse {
    fn start(&self, core: &Arc<Core>, plan: &RelayPlan) {
        for url in &plan.configured {
            assert!(core.relays().set_uplink(url, plan.generation, "connecting"));
            core.set_uplink(url, plan.generation, "up");
            core.set_uplink(url, plan.generation, "connecting");
        }
    }
    fn stop(&self, _core: &Arc<Core>, _why: &str) {}
}

struct Reached;

impl ReachPolicy for Reached {
    fn meant_to_be_reached(&self, _core: &Core) -> bool {
        true
    }
}

struct Links;

impl Lane for Links {
    fn name(&self) -> &'static str {
        "links"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.reach(Arc::new(Reached));
        at.links(Arc::new(Pulse))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_uplink_pulse_before_the_advice_looks_still_advises_off() {
    let s = scratch(&["https://relay.example"]);
    let mut o = DiscoveryOptions::new(ChannelTag::Release);
    o.mdns = MdnsMode::Off;
    o.windows = false;
    o.interfaces = Some(Arc::new(Vec::new));
    o.default_route = Some(Arc::new(|| None));
    // a long window: without the latch the advice would stay undecided, then say "lan"
    o.lan_advice_window = Duration::from_secs(600);
    let lane = DiscoveryLane::new(o);
    let mut opts = s.options();
    opts.zero_relay_anonymous = false;
    let r = start(&s, opts, &[&Links, &lane]).await;
    assert!(r.core.relays().reached_up());
    assert_ne!(r.core.relays().uplink_state(), "up", "the pulse is over");
    until(|| !r.core.lan_advice().is_empty()).await;
    assert_eq!(r.core.lan_advice(), "off");
    r.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
