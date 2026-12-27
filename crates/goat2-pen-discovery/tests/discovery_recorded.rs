//! What Go sent and read on live multicast (224.0.0.251:5353, `TestDiscoveryLiveHelper` of
//! `pen/conformance-vectors/host/discovery_test.go` at goat2 2b747c0bf5), recorded in `go_recorded/discovery_live.json`
//! and replayed on the in-memory bus: a Go advertiser found by the Rust browser and withdrawn by its goodbye, and the
//! Rust runtime, whose packets are the ones a Go browser found and forgot it by. `discovery_live.rs` runs the same on a
//! real socket. Time is Tokio's paused clock, so nothing waits in real time.

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_discovery::mdns::{
    Browser, BrowserOptions, Cache, Discovery, DiscoveryOptions, MemoryBus, MemoryTransport,
    Record, Transport,
};
use serde_json::{Value, json};
use tokio::time::{Instant, timeout};

fn recorded(name: &str) -> Value {
    let all: Value = serde_json::from_str(include_str!("go_recorded/discovery_live.json")).unwrap();
    all[name].clone()
}

fn packets(v: &Value) -> Vec<Vec<u8>> {
    let unhex = |s: &str| {
        let digits = (0..s.len()).step_by(2);
        digits
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    };
    let all: Vec<_> = v.as_array().unwrap().iter().collect();
    assert!(!all.is_empty());
    all.iter().map(|p| unhex(p.as_str().unwrap())).collect()
}

async fn next(t: &MemoryTransport, within: Duration) -> Option<Vec<u8>> {
    let mut buf = [0; 4096];
    let (n, _) = timeout(within, t.recv_from(&mut buf)).await.ok()?.unwrap();
    Some(buf[..n].to_vec())
}

#[tokio::test(start_paused = true)]
async fn go_advertiser_to_rust_browser_and_goodbye() {
    let go = recorded("goAdvertiser");
    let said = &go["record"];
    let (node, mesh) = (
        said["node"].as_str().unwrap(),
        said["mesh"].as_str().unwrap(),
    );
    let instance = said["instance"].as_str().unwrap();
    let bus = MemoryBus::new();
    let advertiser = Arc::new(bus.join("go"));
    let browser = Browser::new(
        Arc::new(bus.join("rust")),
        Arc::new(Cache::with_mesh_filter(mesh)),
        BrowserOptions::default(),
    );
    // Go's advertiser answers a query with its record.
    let answers = packets(&go["advertising"]);
    let query = packets(&recorded("goBrowser")["given"])[1].clone();
    let answering = tokio::spawn({
        let advertiser = Arc::clone(&advertiser);
        async move {
            let asked = next(&advertiser, Duration::from_secs(20)).await;
            assert_eq!(asked, Some(query), "the Rust browser's query");
            for p in &answers {
                advertiser.send_to(p, None).await.unwrap();
            }
        }
    });
    let find = |peers: Vec<Record>| peers.into_iter().find(|p| p.node_id == node);
    let found = find(browser.browse(Duration::from_secs(1), mesh).await.unwrap())
        .expect("the Rust browser never heard the Go advertiser");
    answering.await.unwrap();
    assert_eq!(found.instance, instance);
    assert_eq!(found.mesh_id, mesh);
    assert_eq!(found.port, 47001);
    assert_eq!(found.version, "go-live");
    assert_eq!(found.caps, vec!["direct", "v2"]);
    assert_eq!(found.host_name, format!("{instance}.local."));
    assert_eq!(
        found.addresses,
        vec![
            "192.168.231.7".parse::<std::net::IpAddr>().unwrap(),
            "fd00::7".parse().unwrap()
        ]
    );
    assert_eq!(found.ttl, 120);

    // The stopped Go advertiser multicasts its goodbye; the entry leaves after the 1 s hold.
    for p in packets(&go["goodbye"]) {
        advertiser.send_to(&p, None).await.unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let window = Duration::from_millis(500);
    while find(browser.browse(window, mesh).await.unwrap()).is_some() {
        assert!(
            Instant::now() < deadline,
            "the Go goodbye never removed the record"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn rust_runtime_to_go_browser_and_goodbye() {
    let go = recorded("goBrowser");
    let (given, goodbye, got) = (packets(&go["given"]), packets(&go["goodbye"]), &go["found"]);
    let (node, mesh, instance) = ("n-rs-recorded", "m-rs-recorded", "live-rs-recorded");
    let rec = Record {
        instance: instance.into(),
        node_id: node.into(),
        mesh_id: mesh.into(),
        port: 47002,
        version: "rust-live".into(),
        caps: vec!["direct".into()],
        addresses: vec!["192.168.231.8".parse().unwrap()],
        ttl: 120,
        ..Default::default()
    };
    let bus = MemoryBus::new();
    let browser = bus.join("go");
    let discovery = Discovery::start(Arc::new(bus.join("rust")), rec, DiscoveryOptions::default())
        .await
        .unwrap();
    // The announcement and the browse query, byte for byte what Go's browser was given; then Go's query (the same
    // bytes) and its answer, the record again.
    let second = Duration::from_secs(1);
    for p in &given {
        assert_eq!(next(&browser, second).await.as_ref(), Some(p));
    }
    // Past the once-a-second limit on multicasting one record.
    // discipline-allow: test-fixed-sleep the paused clock steps, no real time passes
    tokio::time::sleep(second).await;
    browser.send_to(&given[1], None).await.unwrap();
    assert_eq!(next(&browser, second).await.as_ref(), Some(&given[0]));

    // From them Go read:
    assert_eq!(got["instance"], instance);
    assert_eq!(got["node"], node);
    assert_eq!(got["mesh"], mesh);
    assert_eq!(got["port"], 47002);
    assert_eq!(got["ver"], "rust-live");
    assert_eq!(got["caps"], json!(["direct"]));
    assert_eq!(got["addrs"], json!(["192.168.231.8"]));
    assert_eq!(got["host"], format!("{instance}.local."));
    // The runtime hears its own announcements over loopback, and never lists itself.
    browser.send_to(&given[0], None).await.unwrap();
    // discipline-allow: test-fixed-sleep the paused clock steps, no real time passes
    tokio::time::sleep(second).await;
    assert_eq!(discovery.cache().len(), 1, "it heard its own announcement");
    assert!(discovery.peers(node, mesh).is_empty());

    // Go's browser dropped the record after this goodbye.
    while next(&browser, Duration::from_millis(1)).await.is_some() {}
    discovery.stop().await.unwrap();
    for p in &goodbye {
        assert_eq!(next(&browser, second).await.as_ref(), Some(p));
    }
}
