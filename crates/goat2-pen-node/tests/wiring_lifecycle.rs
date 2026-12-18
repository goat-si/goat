//! The assembled node (`goat2_pen_node::wiring::NodeLanes`) releases everything once its daemon stopped and its owner
//! dropped the lanes: no ownership cycle between the lanes keeps the core, membership or the shared state alive (review
//! round 1 of P2-2a: membership's dialer held the shared state that holds membership), also when the embedder dropped the
//! lanes right after installing them (review round 2: the daemon's task keeps the shared state while it runs).
#![cfg(unix)]

#[path = "p2c_support.rs"]
mod support;

use std::sync::Arc;

use goat2_pen_node::Daemon;
use goat2_pen_node::discovery::MdnsMode;
use goat2_pen_node::wiring::{NodeLanes, NodeOptions};
use goat2_pen_proto::wire::ChannelTag;
use support::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_node_releases_its_core_and_lanes() {
    let s = scratch(&[]);
    let logs = Logs::default();
    let mut opts = options(&s, true, &logs);
    let (tx, rx) = tokio::sync::oneshot::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut node = NodeOptions::new(ChannelTag::Release, false);
    node.discovery.mdns = MdnsMode::Off;
    let lanes = NodeLanes::new(node);
    let mut d = Daemon::new(opts).unwrap();
    lanes.install(&mut d).unwrap();
    let core = Arc::downgrade(d.core());
    let membership = Arc::downgrade(&lanes.membership().node().unwrap());
    let sessions = Arc::downgrade(&lanes.sessions().sessions());
    // an embedder may drop the lanes once they are installed: the daemon's own task keeps what they share
    drop(lanes);
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
    core.upgrade()
        .unwrap()
        .stop(goat2_pen_node::StopReason::Stopped);
    tokio::time::timeout(WAIT, task)
        .await
        .expect("the daemon stopped in time")
        .unwrap()
        .unwrap();
    // the lane tasks ended with the daemon; what they spawned is gone once the runtime ran them to their end
    until("the core is released", || core.upgrade().is_none()).await;
    assert!(membership.upgrade().is_none(), "membership is still held");
    assert!(
        sessions.upgrade().is_none(),
        "the sessions lane is still held"
    );
}
