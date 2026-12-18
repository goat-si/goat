//! P2-F: the LAN and mDNS candidates of a node in lan mode, through `Daemon::install(&DiscoveryLane)`: the LAN
//! diagnosis (`lan_unreachable` when the self-probe fails everywhere), the direct candidates (the signed addrs first,
//! then the LAN addresses that passed the self-probe, never a virtual adapter), the `addrs` answer, the signed addrs
//! record in the view, and mDNS both ways over an in-memory bus (this node's record as a peer hears it, and only the
//! peers of its own mesh in its cache and in a member's direct URLs).
//!
//! The listener binds loopback and reports the wildcard (the `listen` seam, Go's `Options.ListenTCP`), so the LAN
//! rules run without listening on the machine's LAN; the interface list and the self-probe are fixtures.
#![cfg(unix)]

mod common;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::*;
use goat2_pen_discovery::directaddrs;
use goat2_pen_discovery::mdns::{
    Discovery, DiscoveryOptions as MdnsOptions, MemoryBus, MemoryTransport, Record,
};
use goat2_pen_node::StopReason;
use goat2_pen_node::discovery::rules::IfaceAddr;
use goat2_pen_node::discovery::{
    ADDRS_FILE, DiscoveryLane, DiscoveryOptions, MdnsMode, SignedAddrs,
};
use goat2_pen_proto::mesh::view::Member;
use goat2_pen_proto::wire::ChannelTag;
use serde_json::Value;

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

async fn status(s: &Scratch) -> Value {
    serde_json::from_slice(&call_verified(&s.sock(), b"{\"op\":\"status\"}\n").await).unwrap()
}

async fn set(s: &Scratch, mode: &str) -> Value {
    let line = format!("{{\"op\":\"direct.set\",\"mode\":\"{mode}\"}}\n");
    serde_json::from_slice(&call_verified(&s.sock(), line.as_bytes()).await).unwrap()
}

async fn peer(
    bus: &Arc<MemoryBus>,
    node: &str,
    mesh: &str,
    addr: &str,
) -> Discovery<MemoryTransport> {
    let rec = Record {
        instance: node.into(),
        node_id: node.into(),
        mesh_id: mesh.into(),
        host_name: format!("{node}.local."),
        port: 7000,
        caps: vec!["direct".into(), "relay".into()],
        addresses: vec![ip(addr)],
        ttl: 120,
        ..Record::default()
    };
    let opts = MdnsOptions {
        browse_every: Duration::from_millis(100),
        browse_window: Duration::from_millis(50),
        ..MdnsOptions::default()
    };
    Discovery::start(Arc::new(bus.join(node)), rec, opts)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lan_and_mdns_candidates_in_lan_mode() {
    let bus = MemoryBus::new();
    let lan_ok = Arc::new(AtomicBool::new(false));
    let mut o = DiscoveryOptions::new(ChannelTag::Release);
    o.windows = false;
    o.mdns = MdnsMode::Memory(Arc::clone(&bus));
    o.mdns_browse_every = Duration::from_millis(100);
    o.mdns_browse_window = Duration::from_millis(50);
    o.lan_check_every = Duration::from_millis(50);
    o.listen = Some(Arc::new(|_addr: &str| {
        let l = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = l.local_addr()?.port();
        Ok((l, SocketAddr::from(([0u16; 8], port))))
    }));
    o.interfaces = Some(Arc::new(|| {
        vec![
            IfaceAddr::new("docker0", 1500, ip("172.17.0.1")),
            IfaceAddr::new("en1", 1500, ip("10.20.0.9")),
            IfaceAddr::new("en0", 1500, ip("192.168.77.5")),
            IfaceAddr::new("tailscale0", 1280, ip("100.100.5.6")),
        ]
    }));
    o.default_route = Some(Arc::new(|| Some(ip("192.168.77.5"))));
    let ok = Arc::clone(&lan_ok);
    o.probe = Some(Arc::new(move |ap: SocketAddr| {
        let pass = ok.load(Ordering::SeqCst) && ap.ip() == ip("192.168.77.5");
        Box::pin(async move {
            if pass {
                Ok(())
            } else {
                Err("connection refused".to_owned())
            }
        })
    }));
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(o);
    let r = start(&s, s.options(), &[&lane]).await;
    let core = Arc::clone(&r.core);
    let mesh = core.view().mesh_id.clone();
    let node = core.keys().node_id.clone();

    // The self-probe fails everywhere: lan mode listens but reports that nothing on the LAN reaches it.
    let on = set(&s, "lan").await;
    let wild = on["direct"].as_str().unwrap().to_owned();
    assert!(wild.starts_with("[::]:"), "{on}");
    until(|| lane.direct().status().error_code == "lan_unreachable").await;
    let st = status(&s).await;
    assert_eq!(st["direct"], Value::from(wild.clone()));
    let why = st["directError"].as_str().unwrap();
    assert!(
        why.contains("does not answer on 192.168.77.5 (connection refused)"),
        "{why}"
    );

    // Now the default route's address answers: a fresh listener is probed afresh.
    lan_ok.store(true, Ordering::SeqCst);
    assert_eq!(set(&s, "off").await["direct"], "off");
    let on = set(&s, "lan").await;
    let port: u16 = on["direct"]
        .as_str()
        .unwrap()
        .parse::<SocketAddr>()
        .unwrap()
        .port();
    let ts = format!("100.100.5.6:{port}");
    let lan = format!("192.168.77.5:{port}");
    // the direct candidates: the signed (Tailscale) address, then the LAN address that passed; never docker0 or en1
    assert_eq!(
        lane.direct().direct_candidates(&core).await,
        [ts.clone(), lan.clone()]
    );
    until(|| lane.direct().status().error_code.is_empty()).await;
    let answer = lane
        .direct()
        .addrs_answer(&core, &["wss://relay.example".to_owned()])
        .await
        .unwrap();
    assert_eq!(
        directaddrs::decode_with_relays(&answer).unwrap(),
        (
            vec![ts.clone(), lan.clone()],
            Some(vec!["wss://relay.example".to_owned()])
        )
    );

    // the signed addrs record follows the listener: in the view and in addrs.json
    let me = core.keys().sign_pub.clone();
    until(|| core.view().members[&me].addrs.as_deref() == Some(&[ts.clone()][..])).await;
    let n = core.view().members[&me].addrs_n;
    // the file is written once the commit (and its save) took effect, so it may land just after the view
    let want = SignedAddrs {
        mesh: mesh.clone(),
        addrs: vec![ts.clone()],
        n,
        key: me.clone(),
    };
    until(|| {
        core.home()
            .read_json(ADDRS_FILE)
            .ok()
            .flatten()
            .and_then(|v| SignedAddrs::from_value(&v))
            == Some(want.clone())
    })
    .await;

    // mDNS: a peer of this mesh and a stranger on the bus
    let p = peer(&bus, "peer-node", &mesh, "10.30.0.4").await;
    let stranger = peer(&bus, "stranger", "another-mesh", "10.30.0.5").await;
    until(|| {
        lane.direct()
            .mdns_peers(&core)
            .iter()
            .any(|r| r.node_id == "peer-node")
    })
    .await;
    assert!(
        lane.direct()
            .mdns_peers(&core)
            .iter()
            .all(|r| r.node_id != "stranger")
    );
    let m = Member {
        node_id: "peer-node".into(),
        addrs: Some(vec!["10.30.0.4:7001".into()]),
        ..Member::default()
    };
    assert_eq!(
        lane.direct().direct_urls_for_member(&core, &m),
        ["ws://10.30.0.4:7001", "ws://10.30.0.4:7000"]
    );
    // the peer hears this node: its listener's port, the LAN address that passed, then the Tailscale one
    until(|| {
        p.peers("peer-node", &mesh).iter().any(|r| {
            r.node_id == node
                && r.port == port
                && r.addresses == [ip("192.168.77.5"), ip("100.100.5.6")]
        })
    })
    .await;
    assert!(
        stranger
            .peers("stranger", "another-mesh")
            .iter()
            .all(|r| r.node_id != node)
    );

    // off withdraws: no listener, no candidates, mDNS stopped, an empty addrs record
    assert_eq!(set(&s, "off").await["direct"], "off");
    assert!(lane.direct().direct_candidates(&core).await.is_empty());
    assert!(lane.direct().mdns_peers(&core).is_empty());
    until(|| {
        let v = core.view();
        v.members[&me].addrs.is_none() && v.members[&me].addrs_n > n
    })
    .await;
    let _ = p.stop().await;
    let _ = stranger.stop().await;
    r.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
