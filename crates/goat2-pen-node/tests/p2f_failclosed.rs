//! P2-F: every direct listener is registered with the admission gate, so the D7a fail-closed state, this node's own
//! leave (a self-revoke in the view) and the shutdown end it at once; a Tailscale call that is under way holds no
//! core lock (status keeps answering) and cannot bring a listener or a serve route back after the node failed closed.
#![cfg(unix)]

mod common;

use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use goat2_pen_node::StopReason;
use goat2_pen_node::discovery::rules::IfaceAddr;
use goat2_pen_node::discovery::{
    DiscoveryLane, DiscoveryOptions, MdnsMode, SERVE_OWNER_FILE, probe_node,
};
use goat2_pen_node::runtime::direct::DirectRequest;
use goat2_pen_proto::mesh::record::{RecordFields, TYPE_REVOKE};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::account_state::SIGNOUT_PENDING_FILE;
use serde_json::{Value, json};
use tokio::sync::Notify;

fn opts() -> DiscoveryOptions {
    let mut o = DiscoveryOptions::new(ChannelTag::Release);
    o.direct_lan = "127.0.0.1:0".into();
    o.mdns = MdnsMode::Off;
    o.windows = false;
    o.interfaces = Some(Arc::new(Vec::new));
    o.default_route = Some(Arc::new(|| None));
    o
}

fn refused(ap: SocketAddr) -> bool {
    TcpStream::connect_timeout(&ap, Duration::from_millis(500)).is_err()
}

/// A daemon started with a loopback listener (`GOAT2_PEN_DIRECT=127.0.0.1:0`); its address, already serving.
async fn listening(
    s: &Scratch,
    lane: &DiscoveryLane,
    signout_every: Duration,
) -> (Running, SocketAddr) {
    let mut o = s.options();
    o.direct = DirectRequest::Listen {
        addr: "127.0.0.1:0".into(),
        private_peers_only: false,
    };
    o.signout_every = signout_every;
    let r = start(s, o, &[lane]).await;
    // the startup open is synchronous: the first status already shows it
    let st: Value =
        serde_json::from_slice(&call_verified(&s.sock(), b"{\"op\":\"status\"}\n").await).unwrap();
    let ap: SocketAddr = st["direct"].as_str().unwrap().parse().unwrap();
    assert_eq!(st["directMode"], "lan");
    assert_eq!(probe_node(ap, &r.core.keys().node_id).await, Ok(()));
    (r, ap)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failing_closed_ends_the_listener_at_once() {
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(opts());
    let (r, ap) = listening(&s, &lane, Duration::from_millis(20)).await;
    std::fs::write(s.path(SIGNOUT_PENDING_FILE), b"").unwrap();
    until(|| r.core.fail_closed().is_some()).await;
    // the gate closed the listener under the hub lock, before the bus announced the state
    until(|| refused(ap)).await;
    assert_eq!(r.core.direct().get().state, "off");
    assert!(lane.direct().direct_addr().is_none());
    // and nothing opens it again: lane ops are refused while failed closed
    let again = call_verified(&s.sock(), b"{\"op\":\"direct.set\",\"mode\":\"lan\"}\n").await;
    assert!(
        String::from_utf8_lossy(&again).contains("this node failed closed"),
        "{}",
        String::from_utf8_lossy(&again)
    );
    assert!(lane.direct().direct_addr().is_none());
    assert!(refused(ap));
    r.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_the_mesh_ends_the_listener() {
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(opts());
    let (r, ap) = listening(&s, &lane, Duration::from_secs(3600)).await;
    let me = s.id.sign_pub_b64();
    let at = r.core.now_ms();
    r.core
        .commit_mesh(|mf| {
            mf.set
                .append(
                    &s.id,
                    TYPE_REVOKE,
                    at,
                    &RecordFields {
                        subjects: Some(vec![me.clone()]),
                        ..RecordFields::default()
                    },
                )
                .map_err(|e| e.to_string())
        })
        .unwrap();
    assert!(r.core.view().revoked.contains_key(&me));
    until(|| refused(ap)).await;
    until(|| r.core.direct().get().state == "off").await;
    r.core.stop(StopReason::Left);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_closes_the_listener_and_the_run_drains_it() {
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(opts());
    let (r, ap) = listening(&s, &lane, Duration::from_secs(3600)).await;
    assert_eq!(
        call_verified(&s.sock(), b"{\"op\":\"stop\"}\n").await,
        b"{\"ok\":true}\n"
    );
    let why = tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(why, StopReason::Stopped);
    // the run returned after the lane's drain: the socket is already gone
    assert!(refused(ap));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_tailscale_call_holds_no_lock_and_brings_nothing_back_after_fail_closed() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = Arc::new(Mutex::new(json!({})));
    let entered = Arc::new(AtomicBool::new(false));
    let added = Arc::new(AtomicBool::new(false));
    let gate = Arc::new(Notify::new());
    let mut o = opts();
    o.windows = true;
    o.direct_lan = format!(":{port}");
    o.interfaces = Some(Arc::new(|| {
        vec![IfaceAddr::new(
            "Tailscale",
            1280,
            "100.101.102.103".parse().unwrap(),
        )]
    }));
    let (c, e, g, bg) = (
        Arc::clone(&config),
        Arc::clone(&entered),
        Arc::clone(&gate),
        Arc::clone(&added),
    );
    o.tailscale = Some(Arc::new(move |args: Vec<String>| {
        let (c, e, g, bg) = (
            Arc::clone(&c),
            Arc::clone(&e),
            Arc::clone(&g),
            Arc::clone(&bg),
        );
        Box::pin(async move {
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            match a.as_slice() {
                ["serve", "status", "--json"] => {
                    if !e.swap(true, Ordering::SeqCst) {
                        // the first read waits until the test lets it go
                        g.notified().await;
                    }
                    Ok(serde_json::to_vec(&*c.lock().unwrap()).unwrap())
                }
                ["serve", "--bg", tcp, to] => {
                    bg.store(true, Ordering::SeqCst);
                    let p = tcp.strip_prefix("--tcp=").unwrap().to_owned();
                    c.lock().unwrap()["TCP"] =
                        json!({p: {"TCPForward": to.strip_prefix("tcp://").unwrap()}});
                    Ok(Vec::new())
                }
                ["serve", _, "off"] => {
                    c.lock().unwrap()["TCP"] = json!({});
                    Ok(Vec::new())
                }
                _ => Err(format!("unexpected {a:?}")),
            }
        })
    }));
    let s = scratch(&[]);
    let mut so = s.options();
    so.signout_every = Duration::from_millis(20);
    let lane = DiscoveryLane::new(o);
    let r = start(&s, so, &[&lane]).await;
    let sock = s.sock();
    let pending = tokio::spawn(async move {
        call_verified(&sock, b"{\"op\":\"direct.set\",\"mode\":\"tailnet\"}\n").await
    });
    until(|| entered.load(Ordering::SeqCst)).await;
    // the op waits on Tailscale with its backend open; the node still answers and commits
    let backend: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    assert!(!refused(backend));
    let st: Value =
        serde_json::from_slice(&call_verified(&s.sock(), b"{\"op\":\"status\"}\n").await).unwrap();
    assert_eq!(st["directMode"], "off");
    assert!(r.core.commit_mesh(|_| Ok(())).is_ok());
    // the node fails closed meanwhile: the backend closes at once
    std::fs::write(s.path(SIGNOUT_PENDING_FILE), b"").unwrap();
    until(|| r.core.fail_closed().is_some()).await;
    until(|| refused(backend)).await;
    gate.notify_one();
    let answer = tokio::time::timeout(WAIT, pending).await.unwrap().unwrap();
    let answer: Value = serde_json::from_slice(&answer).unwrap();
    // the run ended while Tailscale was asked: the op publishes no mode and says so, no route is added after it,
    // nothing listens, nothing is fronted
    assert_eq!(
        answer,
        json!({"error": "direct.set while the daemon is not running"})
    );
    assert!(
        !added.load(Ordering::SeqCst),
        "a route was added after the node failed closed"
    );
    assert!(
        config.lock().unwrap()["TCP"]
            .as_object()
            .is_none_or(serde_json::Map::is_empty)
    );
    assert!(!s.path(SERVE_OWNER_FILE).exists());
    assert!(refused(backend));
    assert_eq!(r.core.direct().get().state, "off");
    r.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

async fn revoke_self(s: &Scratch, core: &Arc<goat2_pen_node::Core>) {
    let me = s.id.sign_pub_b64();
    let at = core.now_ms();
    core.commit_mesh(|mf| {
        mf.set
            .append(
                &s.id,
                TYPE_REVOKE,
                at,
                &RecordFields {
                    subjects: Some(vec![me.clone()]),
                    ..RecordFields::default()
                },
            )
            .map_err(|e| e.to_string())
    })
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_stops_mdns_and_every_lane_op() {
    use goat2_pen_discovery::mdns::{
        Discovery, DiscoveryOptions as MdnsOptions, MemoryBus, Record,
    };
    let bus = MemoryBus::new();
    let mut o = opts();
    o.mdns = MdnsMode::Memory(Arc::clone(&bus));
    o.mdns_browse_every = Duration::from_millis(100);
    o.mdns_browse_window = Duration::from_millis(50);
    o.interfaces = Some(Arc::new(|| {
        vec![IfaceAddr::new("en0", 1500, "192.168.50.2".parse().unwrap())]
    }));
    o.probe = Some(Arc::new(|_| Box::pin(async { Ok(()) })));
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(o);
    let (r, ap) = listening(&s, &lane, Duration::from_secs(3600)).await;
    let mesh = r.core.view().mesh_id.clone();
    let node = r.core.keys().node_id.clone();
    let peer = Discovery::start(
        Arc::new(bus.join("peer")),
        Record {
            instance: "peer".into(),
            node_id: "peer".into(),
            mesh_id: mesh.clone(),
            port: 7000,
            addresses: vec!["192.168.50.3".parse().unwrap()],
            ttl: 120,
            ..Record::default()
        },
        MdnsOptions {
            browse_every: Duration::from_millis(100),
            browse_window: Duration::from_millis(50),
            ..MdnsOptions::default()
        },
    )
    .await
    .unwrap();
    until(|| peer.peers("peer", &mesh).iter().any(|p| p.node_id == node)).await;

    revoke_self(&s, &r.core).await;
    // the whole discovery run stops with the revoke, before any daemon stop: listener, mDNS (its goodbye), ops
    until(|| refused(ap)).await;
    until(|| !peer.peers("peer", &mesh).iter().any(|p| p.node_id == node)).await;
    assert_eq!(r.core.direct().get().state, "off");
    let again = call_verified(&s.sock(), b"{\"op\":\"direct.set\",\"mode\":\"lan\"}\n").await;
    assert_eq!(
        again,
        b"{\"error\":\"direct.set while the daemon is not running\"}\n"
    );
    assert!(refused(ap));
    let _ = peer.stop().await;
    r.core.stop(StopReason::Left);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_removes_the_tailscale_serve_route() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = Arc::new(Mutex::new(json!({})));
    let mut o = opts();
    o.windows = true;
    o.direct_lan = format!(":{port}");
    o.interfaces = Some(Arc::new(|| {
        vec![IfaceAddr::new(
            "Tailscale",
            1280,
            "100.101.102.103".parse().unwrap(),
        )]
    }));
    let c = Arc::clone(&config);
    o.tailscale = Some(Arc::new(move |args: Vec<String>| {
        let c = Arc::clone(&c);
        Box::pin(async move {
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            let mut cfg = c.lock().unwrap();
            match a.as_slice() {
                ["serve", "status", "--json"] => Ok(serde_json::to_vec(&*cfg).unwrap()),
                ["serve", "--bg", tcp, to] => {
                    let p = tcp.strip_prefix("--tcp=").unwrap().to_owned();
                    cfg["TCP"] = json!({p: {"TCPForward": to.strip_prefix("tcp://").unwrap()}});
                    Ok(Vec::new())
                }
                ["serve", _, "off"] => {
                    cfg["TCP"] = json!({});
                    Ok(Vec::new())
                }
                _ => Err(format!("unexpected {a:?}")),
            }
        })
    }));
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(o);
    let r = start(&s, s.options(), &[&lane]).await;
    let tn: Value = serde_json::from_slice(
        &call_verified(&s.sock(), b"{\"op\":\"direct.set\",\"mode\":\"tailnet\"}\n").await,
    )
    .unwrap();
    assert_eq!(tn["direct"], json!(format!("100.101.102.103:{port}")));
    assert!(s.path(SERVE_OWNER_FILE).exists());

    revoke_self(&s, &r.core).await;
    // the route this node added goes with the revoke, before any daemon stop
    until(|| {
        config.lock().unwrap()["TCP"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
    })
    .await;
    until(|| !s.path(SERVE_OWNER_FILE).exists()).await;
    assert_eq!(r.core.direct().get().state, "off");
    assert!(refused(format!("127.0.0.1:{port}").parse().unwrap()));
    r.core.stop(StopReason::Left);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
