//! The shared-socket runtime on an in-memory bus: two nodes of one mesh find each other through the browse burst,
//! a node of another mesh is filtered out, the TTL/2 re-announce refreshes the entry, and a stop's goodbye removes the
//! node after the one-second hold. Time is Tokio's paused clock, so no test waits in real time.

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_discovery::mdns::{Discovery, DiscoveryOptions, MemoryBus, Record};

fn record(instance: &str, node: &str, mesh: &str, ttl: u32) -> Record {
    Record {
        instance: instance.into(),
        node_id: node.into(),
        mesh_id: mesh.into(),
        port: 7000,
        addresses: vec!["10.0.0.2".parse().unwrap()],
        ttl,
        ..Default::default()
    }
}

#[tokio::test(start_paused = true)]
async fn nodes_find_each_other_and_goodbye_removes() {
    let bus = MemoryBus::new();
    let a = Discovery::start(
        Arc::new(bus.join("a")),
        record("a", "n-a", "m1", 120),
        DiscoveryOptions::default(),
    )
    .await
    .unwrap();
    let b = Discovery::start(
        Arc::new(bus.join("b")),
        record("b", "n-b", "m1", 120),
        DiscoveryOptions::default(),
    )
    .await
    .unwrap();
    let other = Discovery::start(
        Arc::new(bus.join("c")),
        record("c", "n-c", "m2", 120),
        DiscoveryOptions::default(),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let names = |d: &Discovery<_>, me: &str| {
        d.peers(me, "m1")
            .into_iter()
            .map(|r| r.node_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&a, "n-a"), vec!["n-b"]);
    assert_eq!(names(&b, "n-b"), vec!["n-a"]);
    assert!(
        other.peers("n-c", "").is_empty(),
        "the m2 cache admits no m1 node"
    );

    // Past the first TTL the entries are still there: re-announces at TTL/2 kept them fresh.
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert_eq!(names(&a, "n-a"), vec!["n-b"]);

    b.stop().await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        names(&a, "n-a"),
        vec!["n-b"],
        "held for one second after the goodbye"
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(names(&a, "n-a").is_empty());
    a.stop().await.unwrap();
    other.stop().await.unwrap();
}
