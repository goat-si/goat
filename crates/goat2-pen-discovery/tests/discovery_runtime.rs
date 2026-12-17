//! The shared-socket runtime on an in-memory bus: two nodes of one mesh find each other through the browse burst,
//! a node of another mesh is filtered out, the TTL/2 re-announce refreshes the entry, and a stop's goodbye removes the
//! node after the one-second hold. Time is Tokio's paused clock, moved with `advance`, so nothing waits in real time.

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_discovery::mdns::{Discovery, DiscoveryOptions, MemoryBus, MemoryTransport, Record};

fn record(instance: &str, node: &str, mesh: &str) -> Record {
    Record {
        instance: instance.into(),
        node_id: node.into(),
        mesh_id: mesh.into(),
        port: 7000,
        addresses: vec!["10.0.0.2".parse().unwrap()],
        ttl: 120,
        ..Default::default()
    }
}

/// Moves the paused clock by d in 10 ms steps, letting the runtime tasks run after each step.
async fn pass(d: Duration) {
    let step = Duration::from_millis(10);
    let mut left = d;
    while !left.is_zero() {
        let s = step.min(left);
        tokio::time::advance(s).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        left -= s;
    }
}

fn names(d: &Discovery<MemoryTransport>, me: &str) -> Vec<String> {
    d.peers(me, "m1").into_iter().map(|r| r.node_id).collect()
}

#[tokio::test(start_paused = true)]
async fn nodes_find_each_other_and_goodbye_removes() {
    let bus = MemoryBus::new();
    let start = |label: &str, rec: Record| {
        let t = Arc::new(bus.join(label));
        async move {
            Discovery::start(t, rec, DiscoveryOptions::default())
                .await
                .unwrap()
        }
    };
    let a = start("a", record("a", "n-a", "m1")).await;
    let b = start("b", record("b", "n-b", "m1")).await;
    let other = start("c", record("c", "n-c", "m2")).await;

    // The start-up browse finds the peer well within one browse window.
    let mut waited = Duration::ZERO;
    while names(&a, "n-a") != ["n-b"] || names(&b, "n-b") != ["n-a"] {
        assert!(
            waited < Duration::from_secs(2),
            "the nodes did not find each other in one browse window"
        );
        pass(Duration::from_millis(10)).await;
        waited += Duration::from_millis(10);
    }
    assert!(
        other.peers("n-c", "").is_empty(),
        "the m2 cache admits no m1 node"
    );

    // Past several TTLs the entries are still there: re-announces at TTL/2 kept them fresh.
    pass(Duration::from_secs(300)).await;
    assert_eq!(names(&a, "n-a"), ["n-b"]);

    b.stop().await.unwrap();
    pass(Duration::from_millis(500)).await;
    assert_eq!(
        names(&a, "n-a"),
        ["n-b"],
        "held for one second after the goodbye"
    );
    pass(Duration::from_millis(600)).await;
    assert!(names(&a, "n-a").is_empty());
    a.stop().await.unwrap();
    other.stop().await.unwrap();
}
