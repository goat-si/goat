//! P3-A behaviour the Go relay's CLI cannot show from outside: short timeouts, the hooks, the counters, `ServeHTTP`'s
//! own caps, sources from other networks, the public origin, memory pressure, `Close`, peers that stop reading, and
//! the queue and large-read budgets. Ports of `pen/internal/relayserver` tests (each test names its Go source).

mod p3a_support;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_pen_proto::wire;
use goat2_pen_relay::budget::BudgetConfig;
use goat2_pen_relay::transport::{Relay, TransportConfig, Wiring};
use goat2_pen_relay::{Config, Hooks, Limits, MemoryPressure, ReadKind, RelayService as _, Role};
use p3a_support::*;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use wire::close_code::{OFFLINE, RELAY_AUTH, TIMEOUT};

/// Records what the hooks see.
#[derive(Default)]
struct Rec {
    events: Mutex<Vec<String>>,
    changed: tokio::sync::Notify,
}

impl Rec {
    fn push(&self, s: String) {
        self.events.lock().unwrap().push(s);
        self.changed.notify_waiters();
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    async fn wait_for(&self, what: &str) {
        within(what, async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if self.events().iter().any(|e| e == what) {
                    return;
                }
                changed.await;
            }
        })
        .await;
    }
}

/// Polls `cond` until it holds, failing the test after [`WAIT`]: the relay's counters have no change notification.
async fn eventually(what: &str, cond: impl Fn() -> bool) {
    within(what, async {
        while !cond() {
            // discipline-allow: test-fixed-sleep bounded poll of counters that have no change notification; within() fails the test after WAIT
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

impl Hooks for Rec {
    fn on_uplink(&self, _node_id: &str) {
        self.push("uplink".into());
    }
    fn on_ack(&self, _node_id: &str, total: u64) {
        self.push(format!("ack {total}"));
    }
    fn on_bad_ack(&self) {
        self.push("bad ack".into());
    }
    fn on_socket_done(&self, _node_id: &str, role: Role) {
        self.push(format!("done {role}"));
    }
    fn on_socket_start(&self, _node_id: &str, role: Role, control: bool) {
        self.push(format!("start {role} control={control}"));
    }
    fn on_read(
        &self,
        _node_id: &str,
        role: Role,
        text: bool,
        len: usize,
        sid: u32,
        kind: ReadKind,
    ) {
        self.push(format!("read {role} text={text} {len} sid={sid} {kind}"));
    }
    fn on_end(&self, role: Role, code: u16) {
        self.push(format!("end {role} {code}"));
    }
    fn on_write_failed(&self, role: Role) {
        self.push(format!("write failed {role}"));
    }
}

fn short(auth: u64, pending: u64, idle: u64) -> Config {
    let ms = Duration::from_millis;
    Config {
        limits: Limits {
            auth_timeout: ms(auth),
            pending_timeout: ms(pending),
            idle_timeout: ms(idle),
            write_timeout: Duration::ZERO,
        },
        ..Config::default()
    }
}

async fn with_hooks(config: Config) -> (RustRelay, Arc<Rec>) {
    let rec = Arc::new(Rec::default());
    let wiring = Wiring {
        hooks: Arc::clone(&rec) as Arc<dyn Hooks>,
        ..Wiring::default()
    };
    (start_rust(config, wiring).await, rec)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_timers_close_unanswered_challenges_sessions_and_idle_sockets() {
    // relayserver_test.go:312-318, 398-416.
    let rs = start_rust(short(300, 0, 0), Wiring::default()).await;
    let mut n = node(
        &rs.target,
        NodeOpts {
            silent: true,
            ..NodeOpts::default()
        },
    )
    .await;
    assert_eq!(n.code().await, i32::from(RELAY_AUTH));

    let rs = start_rust(short(0, 300, 0), Wiring::default()).await;
    let mut n = ready(&rs.target, NodeOpts::default()).await;
    let mut s = open(&rs.target, &mut n, true).await;
    assert_eq!(s.c.code().await, i32::from(TIMEOUT));
    assert_eq!(n.close_of(s.sid).await, TIMEOUT);

    let rs = start_rust(short(0, 0, 300), Wiring::default()).await;
    let mut n = node(&rs.target, NodeOpts::default()).await;
    assert_eq!(n.code().await, i32::from(TIMEOUT));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_a_ping_keeps_a_socket_past_the_idle_timeout() {
    // Six pings 250 ms apart span 1.5 s, past the 1 s idle timeout; each resets it with 750 ms to spare.
    let rs = start_rust(short(0, 0, 1000), Wiring::default()).await;
    let mut n = ready(&rs.target, NodeOpts::default()).await;
    for _ in 0..6 {
        // discipline-allow: test-fixed-sleep the time passing between pings is what this test checks
        tokio::time::sleep(Duration::from_millis(250)).await;
        n.wait_online().await;
    }
    assert!(rs.relay.online(&n.node_id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_hooks_see_sockets_reads_acks_and_ends() {
    let (rs, rec) = with_hooks(Config::default()).await;
    let t = &rs.target;
    let mut n = ready(
        t,
        NodeOpts {
            no_ack: true,
            ..NodeOpts::default()
        },
    )
    .await;
    let s = open(t, &mut n, true).await;
    let ctl = WsPeer::dial(t, &format!("/v1/client/{}?channel=control", n.node_id), &[])
        .await
        .0;
    n.expect(wire::FRAME_OPEN, 0).await;
    s.c.send(b"abc").await;
    n.expect(wire::FRAME_DATA, s.sid).await;
    n.send_text("a:32").await;
    rec.wait_for("ack 32").await;
    n.send_text("a:1").await;
    assert_eq!(n.code().await, 4402);
    rec.wait_for("done node").await;
    drop(ctl);
    let ev = rec.events();
    for want in [
        "start node control=false",
        "read node text=false 96 sid=0 auth",
        "uplink",
        "start client control=false",
        "start client control=true",
        "read client text=false 3 sid=1 data",
        "read node text=true 4 sid=0 text",
        "bad ack",
        "end node 4402",
        "end client 4404",
    ] {
        assert!(ev.iter().any(|e| e == want), "missing {want:?} in {ev:#?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_a_room_is_freed_and_every_counter_returns_to_zero() {
    // relayserver_test.go:674-689 and lifecycle_internal_test.go:228-338.
    let (rs, rec) = with_hooks(Config::default()).await;
    let t = &rs.target;
    for round in 0..3 {
        let mut n = ready(t, NodeOpts::default()).await;
        assert_eq!(rs.relay.rooms(), 1, "round {round}");
        let mut a = active(t, &mut n, true).await;
        let b = open(t, &mut n, true).await;
        a.c.send(&vec![7; 200 << 10]).await;
        n.expect(wire::FRAME_DATA, a.sid).await;
        n.frame_out(wire::FRAME_DATA, a.sid, &vec![1; 300 << 10])
            .await;
        a.c.msg().await;
        drop(b);
        let mut refused = client(t, &identity().node_id(), true).await;
        assert_eq!(refused.code().await, i32::from(OFFLINE));
        n.close(Some(1000)).await;
        a.c.ended().await;
    }
    eventually("every socket to end", || {
        rs.relay.sockets() == 0 && rs.relay.rooms() == 0
    })
    .await;
    assert_eq!(rs.relay.sources(), 0);
    assert_eq!(rs.relay.queued(), 0);
    assert_eq!(rs.relay.reading(), 0);
    assert!(rec.events().iter().filter(|e| *e == "done node").count() >= 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_serve_http_caps_answer_429_and_count_an_ipv6_slash_64_as_one_source() {
    // relayserver_test.go:641-656 (without the listener's caps, as Go's test serves ServeHTTP alone) and 721-754.
    let relay = Relay::new(
        Config {
            transport: TransportConfig {
                max_sockets: 2,
                ..TransportConfig::default()
            },
            ..Config::default()
        },
        Wiring::default(),
    )
    .unwrap();
    let rs = serve_with(relay, false, None).await;
    let _a = node(
        &rs.target,
        NodeOpts {
            silent: true,
            ..NodeOpts::default()
        },
    )
    .await;
    let _b = node(
        &rs.target,
        NodeOpts {
            silent: true,
            ..NodeOpts::default()
        },
    )
    .await;
    let path = format!("/v1/node/{}", identity().node_id());
    assert_eq!(dial_status(&rs.target, &path, &[]).await, 429);

    let relay = Relay::new(
        Config {
            transport: TransportConfig {
                max_per_ip: 1,
                ..TransportConfig::default()
            },
            ..Config::default()
        },
        Wiring::default(),
    )
    .unwrap();
    let from: RemoteOf = Arc::new(|req| {
        req.headers()
            .get("x-test-from")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<SocketAddr>().ok())
    });
    let rs = serve_with(relay, false, Some(from)).await;
    let mut held = Vec::new();
    for (addr, want) in [
        ("[2001:db8:1:2::1]:4000", 101),
        ("[2001:db8:1:2:ffff::9]:4001", 429),
        ("[2001:db8:1:3::1]:4002", 101),
    ] {
        let path = format!("/v1/node/{}", identity().node_id());
        if want == 101 {
            held.push(
                WsPeer::dial(&rs.target, &path, &[("x-test-from", addr)])
                    .await
                    .0,
            );
        } else {
            assert_eq!(
                dial_status(&rs.target, &path, &[("x-test-from", addr)]).await,
                want,
                "{addr}"
            );
        }
    }
    assert_eq!(rs.relay.sources(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_with_a_public_origin_other_hosts_get_421_and_only_that_origin_authenticates() {
    // relayserver_test.go:608-639.
    let rs = start_rust(
        Config {
            transport: TransportConfig {
                public_origin: "ws://relay.test".into(),
                ..TransportConfig::default()
            },
            ..Config::default()
        },
        Wiring::default(),
    )
    .await;
    let t = &rs.target;
    let path = format!("/v1/node/{}", identity().node_id());
    assert_eq!(
        dial_status(t, &path, &[("host", "other.example")]).await,
        421
    );
    let mut wrong = node(
        t,
        NodeOpts {
            host: Some("relay.test".into()),
            origin: Some("ws://other.example".into()),
            ..NodeOpts::default()
        },
    )
    .await;
    assert_eq!(wrong.code().await, i32::from(RELAY_AUTH));
    let mut right = node(
        t,
        NodeOpts {
            host: Some("relay.test".into()),
            origin: Some("ws://relay.test".into()),
            ..NodeOpts::default()
        },
    )
    .await;
    right.wait_online().await;
    assert!(rs.relay.online(&right.node_id));
}

struct Tight(AtomicBool);

impl MemoryPressure for Tight {
    fn tight(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_memory_pressure_refuses_upgrades_1013_busy() {
    // part83_internal_test.go:42-60.
    let tight = Arc::new(Tight(AtomicBool::new(true)));
    let wiring = Wiring {
        memory_pressure: Some(Arc::clone(&tight) as Arc<dyn MemoryPressure>),
        ..Wiring::default()
    };
    let rs = start_rust(Config::default(), wiring).await;
    let mut p = WsPeer::dial(
        &rs.target,
        &format!("/v1/node/{}", identity().node_id()),
        &[],
    )
    .await
    .0;
    let end = p.ended().await;
    assert_eq!((end.code, end.reason.as_str()), (1013, "busy"));
    tight.0.store(false, Ordering::SeqCst);
    ready(&rs.target, NodeOpts::default()).await;
    eventually("the refused socket to be given back", || {
        rs.relay.sockets() == 1
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_drop_uplink_close_and_online() {
    let rs = start_rust(Config::default(), Wiring::default()).await;
    let t = &rs.target;
    let mut n = ready(t, NodeOpts::default()).await;
    let mut s = active(t, &mut n, true).await;
    assert!(rs.relay.online(&n.node_id));
    assert!(rs.relay.drop_uplink(&n.node_id));
    assert_eq!(n.code().await, -1, "an aborted uplink gets no close frame");
    assert_eq!(s.c.code().await, i32::from(OFFLINE));
    assert!(!rs.relay.online(&n.node_id));
    assert!(!rs.relay.drop_uplink(&n.node_id));

    let mut n = ready(t, NodeOpts::default()).await;
    rs.relay.close().await;
    assert_eq!(n.code().await, -1);
    let path = format!("/v1/node/{}", identity().node_id());
    assert_eq!(
        dial_status(t, &path, &[]).await,
        429,
        "a closing relay takes no new socket"
    );
}

/// Upgrades a client session over raw TCP with a tiny receive buffer, then never reads (Go's `stuckClient`).
async fn stuck_client(t: &Target, node_id: &str) -> TcpStream {
    let sock = tokio::net::TcpSocket::new_v4().unwrap();
    sock.set_recv_buffer_size(4096).unwrap();
    let mut c = sock.connect(t.addr().parse().unwrap()).await.unwrap();
    let req = format!(
        "GET /v1/client/{node_id} HTTP/1.1\r\nHost: {}\r\n{}\r\n\r\n",
        t.addr(),
        UPGRADE.join("\r\n")
    );
    c.write_all(req.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        c.read_exact(&mut b).await.unwrap();
        head.push(b[0]);
    }
    assert!(head.starts_with(b"HTTP/1.1 101"));
    c
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_a_peer_that_stops_reading_is_dropped_after_the_write_timeout() {
    // relayserver_test.go:579-606.
    let mut config = Config::default();
    config.limits.write_timeout = Duration::from_millis(300);
    let (rs, rec) = with_hooks(config).await;
    let t = &rs.target;
    let mut n = ready(t, NodeOpts::default()).await;
    let _stuck = stuck_client(t, &n.node_id).await;
    let sid = n.expect(wire::FRAME_OPEN, 0).await.1;
    let chunk = vec![0u8; 64 << 10];
    for _ in 0..(4 << 20) / chunk.len() - 1 {
        n.frame_out(wire::FRAME_DATA, sid, &chunk).await;
    }
    rec.wait_for("done client").await;
    assert!(rec.events().iter().any(|e| e == "write failed client"));
    assert_ne!(
        n.close_of(sid).await,
        0,
        "the node was told the session ended"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_session_data_past_the_queue_budget_ends_its_session_4408() {
    // budget_internal_test.go:12-45 and share_internal_test.go:31-77: a client that stops reading fills only its own
    // share; its session ends, the uplink and other sessions stay.
    let mut config = Config {
        budget: BudgetConfig {
            max_queued: 1 << 20,
            max_queued_per_source: 1 << 20,
            max_reading: 0,
        },
        ..Config::default()
    };
    config.limits.write_timeout = Duration::from_secs(30);
    let rs = start_rust(config, Wiring::default()).await;
    let t = &rs.target;
    let mut n = ready(t, NodeOpts::default()).await;
    let _stuck = stuck_client(t, &n.node_id).await;
    let sid = n.expect(wire::FRAME_OPEN, 0).await.1;
    let chunk = vec![0u8; 64 << 10];
    for _ in 0..48 {
        n.frame_out(wire::FRAME_DATA, sid, &chunk).await;
    }
    assert_eq!(n.close_of(sid).await, TIMEOUT);
    assert!(rs.relay.queued() <= 1 << 20);
    let other = active(t, &mut n, true).await;
    other.c.send(b"still here").await;
    assert_eq!(n.expect(wire::FRAME_DATA, other.sid).await.2, b"still here");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_a_message_the_large_read_pool_cannot_hold_ends_its_session_4408() {
    // held_internal_test.go:105-136 through a socket: one source holds an eighth of MaxReading (here 128 KiB), so a
    // 300 KiB message cannot grow past 208 KiB, while a 100 KiB one needs no charge at all.
    let config = Config {
        budget: BudgetConfig {
            max_reading: 1 << 20,
            ..BudgetConfig::default()
        },
        ..Config::default()
    };
    let rs = start_rust(config, Wiring::default()).await;
    let t = &rs.target;
    let mut n = ready(t, NodeOpts::default()).await;
    let mut s = active(t, &mut n, true).await;
    s.c.send(&vec![1; 100 << 10]).await;
    assert_eq!(n.expect(wire::FRAME_DATA, s.sid).await.2.len(), 100 << 10);
    s.c.send(&vec![1; 300 << 10]).await;
    assert_eq!(s.c.code().await, i32::from(TIMEOUT));
    assert_eq!(n.close_of(s.sid).await, TIMEOUT);
    eventually("the read charge to go back", || rs.relay.reading() == 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_limits_left_zero_mean_the_contract_defaults() {
    // relayserver_test.go:756-778.
    let rs = start_rust(Config::default(), Wiring::default()).await;
    assert_eq!(rs.relay.limits(), Limits::DEFAULT);
    let n = ready(&rs.target, NodeOpts::default()).await;
    let mut c = client(&rs.target, &n.node_id, true).await;
    c.send_text("ping").await;
    assert_eq!(c.text().await, "pong");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3a_the_admin_listener_serves_health_and_404s() {
    let relay = Relay::new(Config::default(), Wiring::default()).unwrap();
    let ln = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = ln.local_addr().unwrap();
    let served = relay.clone();
    tokio::spawn(async move {
        loop {
            let (conn, peer) = ln.accept().await.unwrap();
            let relay = served.clone();
            tokio::spawn(async move {
                let svc = hyper::service::service_fn(move |req| {
                    let relay = relay.clone();
                    async move {
                        Ok::<_, std::convert::Infallible>(
                            relay
                                .serve_admin(
                                    req,
                                    goat2_pen_relay::Peer {
                                        remote: peer,
                                        tls: false,
                                    },
                                )
                                .await,
                        )
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(conn), svc)
                    .await;
            });
        }
    });
    let t = Target {
        url: format!("http://{addr}"),
    };
    let h = get(&t, "/healthz", &[]).await;
    assert_eq!(
        (h.status, h.body.as_str()),
        (200, r#"{"ok":true,"version":"pen-relay/1.0"}"#)
    );
    for p in [
        "/entitlement/observe",
        "/revocations/push",
        "/owner-slot",
        "/v1/node/x",
    ] {
        let a = get(&t, p, &[]).await;
        assert_eq!((a.status, a.body.as_str()), (404, "not found\n"), "{p}");
    }
}
