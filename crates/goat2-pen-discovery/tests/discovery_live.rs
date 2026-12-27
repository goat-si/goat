//! Live IPv4 multicast on 224.0.0.251:5353 between two sockets of this crate, both ways: an advertiser found by the
//! browser and withdrawn by its goodbye, and the runtime found by a browser and withdrawn the same way. Both ends turn
//! multicast loopback on so one host hears itself (Go's own `ListenMulticastUDP` turns it off). The same runs with Go's
//! recorded packets are in `discovery_recorded.rs`.
//!
//! Ignored by default: it needs port 5353 shareable with `SO_REUSEADDR` and a multicast route. Run it with
//! `cargo test -p goat2-pen-discovery --test discovery_live -- --ignored` on Linux or macOS.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_pen_discovery::mdns::{
    Advertiser, AdvertiserOptions, Browser, BrowserOptions, Cache, Discovery, DiscoveryOptions,
    MulticastOptions, MulticastTransport, Record,
};
use tokio::time::Instant;

fn run_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{}-{}", std::process::id(), nanos % 1_000_000_000)
}

fn loopback_transport() -> Arc<MulticastTransport> {
    Arc::new(
        MulticastTransport::listen_v4_with(MulticastOptions {
            interface: None,
            loopback: true,
        })
        .expect("open 224.0.0.251:5353"),
    )
}

/// Browses until the node is listed (or no longer), within the bound; its last record.
async fn browse_until(
    browser: &Browser<MulticastTransport>,
    (node, mesh): (&str, &str),
    listed: bool,
) -> Option<Record> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let window = Duration::from_millis(500);
        let peers = browser.browse(window, mesh).await.unwrap();
        let found = peers.into_iter().find(|p| p.node_id == node);
        if found.is_some() == listed {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "the browser never saw listed = {listed}"
        );
    }
}

fn browser(mesh: &str) -> Browser<MulticastTransport> {
    Browser::new(
        loopback_transport(),
        Arc::new(Cache::with_mesh_filter(mesh)),
        BrowserOptions::default(),
    )
}

#[tokio::test]
#[ignore = "live multicast: needs a multicast route; run with --ignored"]
async fn advertiser_to_browser_and_goodbye() {
    let id = run_id();
    let (node, mesh, instance) = (
        format!("n-ad-{id}"),
        format!("m-ad-{id}"),
        format!("live-ad-{id}"),
    );
    let rec = Record {
        instance: instance.clone(),
        node_id: node.clone(),
        mesh_id: mesh.clone(),
        port: 47001,
        version: "ad-live".into(),
        caps: vec!["direct".into(), "v2".into()],
        addresses: vec!["192.168.231.7".parse().unwrap(), "fd00::7".parse().unwrap()],
        ttl: 120,
        ..Default::default()
    };
    let addresses = rec.addresses.clone();
    let advertiser =
        Advertiser::new(rec, loopback_transport(), AdvertiserOptions::default()).unwrap();
    advertiser.start().await.unwrap();
    let browser = browser(&mesh);
    let found = browse_until(&browser, (&node, &mesh), true).await.unwrap();
    assert_eq!(found.instance, instance);
    assert_eq!(found.mesh_id, mesh);
    assert_eq!(found.port, 47001);
    assert_eq!(found.version, "ad-live");
    assert_eq!(found.caps, vec!["direct", "v2"]);
    assert_eq!(found.host_name, format!("{instance}.local."));
    assert_eq!(found.addresses, addresses);
    assert_eq!(found.ttl, 120);

    advertiser.stop().await.unwrap();
    browse_until(&browser, (&node, &mesh), false).await;
}

#[tokio::test]
#[ignore = "live multicast: needs a multicast route; run with --ignored"]
async fn runtime_to_browser_and_goodbye() {
    let id = run_id();
    let (node, mesh, instance) = (
        format!("n-rs-{id}"),
        format!("m-rs-{id}"),
        format!("live-rs-{id}"),
    );
    let rec = Record {
        instance: instance.clone(),
        node_id: node.clone(),
        mesh_id: mesh.clone(),
        port: 47002,
        version: "rust-live".into(),
        caps: vec!["direct".into()],
        addresses: vec!["192.168.231.8".parse().unwrap()],
        ttl: 120,
        ..Default::default()
    };
    let addresses = rec.addresses.clone();
    let discovery = Discovery::start(loopback_transport(), rec, DiscoveryOptions::default())
        .await
        .unwrap();
    let browser = browser(&mesh);
    let found = browse_until(&browser, (&node, &mesh), true).await.unwrap();
    assert_eq!(found.instance, instance);
    assert_eq!(found.mesh_id, mesh);
    assert_eq!(found.port, 47002);
    assert_eq!(found.version, "rust-live");
    assert_eq!(found.caps, vec!["direct"]);
    assert_eq!(found.host_name, format!("{instance}.local."));
    assert_eq!(found.addresses, addresses);
    // The runtime hears its own announcements over loopback, and never lists itself.
    assert!(discovery.peers(&node, &mesh).is_empty());

    discovery.stop().await.unwrap();
    browse_until(&browser, (&node, &mesh), false).await;
}
