//! Unit and concurrency regression tests for [`super::Relay`] and [`super::Core`].

use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use super::*;
use crate::accounting::Meter;
use crate::budget::OutQueue;
use crate::policy::Token;
use crate::policy::entitlement::Entitlement;
use crate::policy::sockets::SocketView;
use crate::room::RoomHost;
use crate::service::RelayService;

struct Sink;

impl crate::budget::WsWriter for Sink {
    fn write(
        &mut self,
        _text: bool,
        _data: Box<[u8]>,
    ) -> crate::budget::WriteFuture<'_, io::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn close(&mut self, _code: u16) -> crate::budget::WriteFuture<'_, ()> {
        Box::pin(async {})
    }
}

#[tokio::test]
async fn an_eviction_while_the_uplink_joins_its_room_is_not_lost() {
    let config = Config {
        transport: TransportConfig {
            max_unauth_per_node: 1,
            ..TransportConfig::default()
        },
        ..Config::default()
    };
    let relay = Relay::new(config, Wiring::default()).unwrap();
    let core = &relay.core;
    let node = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let (first, none, _h1) = core
        .reserve(
            node,
            "192.0.2.1",
            Role::Node,
            false,
            true,
            SocketJwt::default(),
            None,
            None,
        )
        .unwrap();
    assert!(none.is_none());
    let (room, _, _) = core.join(&first);
    let (_second, victim, _h2) = core
        .reserve(
            node,
            "192.0.2.1",
            Role::Node,
            false,
            true,
            SocketJwt::default(),
            None,
            None,
        )
        .unwrap();
    let victim = victim.expect("the oldest unauthenticated uplink is the victim");
    assert_eq!(victim.id, first.id);
    core.evict(&victim);
    let out = OutQueue::start(
        Box::new(Sink),
        Arc::clone(&first.abort),
        Duration::from_secs(10),
        None,
        None,
    );
    room.join(Arc::clone(&first), out);
    assert_eq!(
        core.publish_room(&first, &room),
        (true, None),
        "the eviction is seen once the room is published"
    );
}

#[test]
fn all_phase3_lane_settings_are_accepted_by_relay_new() {
    let mut c = Config::default();
    c.tunnel.enable_v2 = true;
    c.policy.revocation_admin_token = Token::new("adm".into());
    c.policy.revocation_stream_token = Token::new("str".into());
    c.policy.trust_proxy_cidrs = vec!["10.0.0.0/8".parse().unwrap()];
    c.accounting.meter = Meter {
        cap: 1 << 20,
        ..Meter::default()
    };
    c.accounting.quota.sessions_per_sec = 5.0;
    let relay = Relay::new(c, Wiring::default()).unwrap();
    assert_eq!(relay.rooms(), 0);
    assert_eq!(relay.sockets(), 0);
}

/// P1 #1 + P2 #1 + P3 #5 regression: a live JWT/entitlement revocation arriving between `Core::join` and
/// `Core::publish_room` (including when the revocation store is full via `Policy::revoke_jwt`) must stamp
/// `pending_kick` with the exact production close code (`4401` for JWT, `4403` for entitlement), count once, and
/// not double-count if a second matching kick pass runs after `publish_room` before `close_joined`.
#[tokio::test]
async fn live_kick_between_join_and_publish_room_is_never_missed() {
    use crate::policy::revocation::{CODE_REVOKED, RevocationEvent};
    let mut cfg = Config::default();
    cfg.policy.max_revocations = 1;
    let relay = Relay::new(cfg, Wiring::default()).unwrap();
    let core = &relay.core;
    // Fill the revocation store so the next revocation cannot persist and relies strictly on live kick.
    let fill = RevocationEvent {
        jti: "already-full".into(),
        ..RevocationEvent::default()
    };
    assert!(relay.policy().revoke_jwt(fill, core.as_ref()).is_ok());

    let node = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let jwt = SocketJwt {
        jti: "jwt-in-flight".into(),
        ..SocketJwt::default()
    };
    let ent = Arc::new(Entitlement {
        account_id: "acct-race".into(),
        jti: "ent-in-flight".into(),
        ..Entitlement::default()
    });
    let (sock, _, _h) = core
        .reserve(
            node,
            "192.0.2.2",
            Role::Client,
            false,
            false,
            jwt,
            Some(ent),
            None,
        )
        .unwrap();
    let (room, _, _) = core.join(&sock);

    // Full-store revocation fails to persist (Err) but STILL runs live kick with CODE_REVOKED (4401)!
    let res = relay.policy().revoke_jwt(
        RevocationEvent {
            jti: "jwt-in-flight".into(),
            ..RevocationEvent::default()
        },
        core.as_ref(),
    );
    assert!(
        res.is_err(),
        "full revocation store must reject persistence"
    );

    let out = OutQueue::start(
        Box::new(Sink),
        Arc::clone(&sock.abort),
        Duration::from_secs(10),
        None,
        None,
    );
    room.join(Arc::clone(&sock), out);
    let (_, pending_kick) = core.publish_room(&sock, &room);
    assert_eq!(
        pending_kick,
        Some(CODE_REVOKED),
        "publish_room must deliver CODE_REVOKED (4401) even when revocation store was full"
    );

    // P2 #1: a second matching kick pass between `publish_room` and `close_joined` must NOT double-count!
    let duplicate_kicks = core.kick_matching_entitlements(&|e| e.jti == "ent-in-flight");
    assert_eq!(
        duplicate_kicks, 0,
        "socket with pending_kick must not be double-counted after publication"
    );

    // Entitlement kick variant on a second joining socket.
    let ent2 = Arc::new(Entitlement {
        account_id: "acct-race-2".into(),
        jti: "ent-in-flight-2".into(),
        ..Entitlement::default()
    });
    let (sock2, _, _h2) = core
        .reserve(
            node,
            "192.0.2.2",
            Role::Client,
            false,
            false,
            SocketJwt::default(),
            Some(ent2),
            None,
        )
        .unwrap();
    let (room2, _, _) = core.join(&sock2);
    let kicked_ent = core.kick_matching_entitlements(&|e| e.jti == "ent-in-flight-2");
    assert_eq!(
        kicked_ent, 1,
        "unpublished joining entitlement socket must be kicked"
    );
    let out2 = OutQueue::start(
        Box::new(Sink),
        Arc::clone(&sock2.abort),
        Duration::from_secs(10),
        None,
        None,
    );
    room2.join(Arc::clone(&sock2), out2);
    let (_, pending_kick2) = core.publish_room(&sock2, &room2);
    assert_eq!(pending_kick2, Some(wire::close_code::RELAY_AUTH));
    assert_eq!(
        core.kick_matching_sockets(CODE_REVOKED, &|v: &SocketView<'_>| v.node_id == node),
        0,
        "already-kicked unpublished sockets must not be recounted by a subsequent node-wide kick"
    );
}

/// P1 #2 regression: concurrent `close()` callers must wait for shutdown completion (including `traffic.stop`),
/// and dropping/cancelling the first `close()` future must not abandon shutdown for another caller.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_and_cancelled_close_waits_for_traffic_flush() {
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let entered_tx = Mutex::new(Some(entered_tx));
    let release_rx = Mutex::new(release_rx);
    let finished = Arc::new(AtomicBool::new(false));
    let finished_w = Arc::clone(&finished);

    let writer: crate::serve::TrafficWriter = Arc::new(move |_bytes: &[u8]| {
        if let Some(tx) = entered_tx.lock().unwrap().take() {
            let _ = tx.send(());
            let _ = release_rx.lock().unwrap().recv();
            finished_w.store(true, Ordering::SeqCst);
        }
        Ok(())
    });

    let relay = Relay::new(
        Config::default(),
        Wiring {
            traffic_writer: Some(writer),
            ..Wiring::default()
        },
    )
    .unwrap();
    // Trigger traffic start and finish a session tally so `traffic.stop` invokes our blocking writer.
    relay.core.ensure_traffic_started();
    let tally = crate::accounting::SessionTally::new(
        &relay.core.env.traffic,
        "cccccccccccccccccccccccccc",
        false,
    );
    tally.add_to_node(10);
    tally.add_from_node(20);
    tally.finish(crate::accounting::SessionEnd {
        answered: true,
        by: "client".into(),
        code: 1000,
        ..crate::accounting::SessionEnd::default()
    });

    // Start `c1` first and wait until it enters the blocking traffic writer (guaranteeing `c1` initiated close).
    let c1 = tokio::spawn({
        let r = relay.clone();
        async move { r.close().await }
    });
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("traffic writer entered by c1");

    // Now start `c2` and poll it synchronously to prove it is genuinely waiting on `c1`'s in-flight close.
    let mut c2_fut = Box::pin(relay.close());
    let noop_waker = futures_util::task::noop_waker();
    let mut cx = std::task::Context::from_waker(&noop_waker);
    assert!(
        c2_fut.as_mut().poll(&mut cx).is_pending(),
        "second close() returned before blocked traffic flush completed"
    );

    // Cancel the original initiator `c1` while shutdown is still blocked, then spawn `c2_fut` to finish.
    c1.abort();
    let _ = c1.await;
    assert!(
        c2_fut.as_mut().poll(&mut cx).is_pending(),
        "second close() must still wait after c1 is cancelled"
    );
    let c2_done = Arc::new(AtomicBool::new(false));
    let c2 = tokio::spawn({
        let d = Arc::clone(&c2_done);
        async move {
            c2_fut.await;
            d.store(true, Ordering::SeqCst);
        }
    });

    // Unblock the writer; second caller must now complete after `finished` is true.
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), c2)
        .await
        .expect("second close timed out")
        .expect("second close join");
    assert!(finished.load(Ordering::SeqCst));
    assert!(c2_done.load(Ordering::SeqCst));
}

/// P1 #3 + P2 #3 regression: `Room::after` / `Room::after_at` uses absolute monotonic deadlines (`sleep_until`)
/// verified deterministically under Tokio's paused clock with zero wall-clock tolerance.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn room_after_captures_deadline_synchronously_when_armed() {
    let relay = Relay::new(Config::default(), Wiring::default()).unwrap();
    let (sock, _, _h) = relay
        .core
        .reserve(
            "dddddddddddddddddddddddddd",
            "192.0.2.3",
            Role::Node,
            false,
            true,
            SocketJwt::default(),
            None,
            None,
        )
        .unwrap();
    let (room, _, _) = relay.core.join(&sock);

    // 1. Standard deadline fires at exact armed + 10s, not early.
    let (tx1, mut rx1) = tokio::sync::oneshot::channel::<()>();
    let _h1 = room.after(Duration::from_secs(10), move |_, _| {
        let _ = tx1.send(());
    });
    tokio::time::advance(Duration::from_secs(9)).await;
    tokio::task::yield_now().await;
    assert!(rx1.try_recv().is_err(), "timer must not fire early");
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert!(rx1.try_recv().is_ok(), "timer must fire at exact deadline");

    // 2. A synchronously captured deadline that has already passed by the time the spawned task is first polled
    //    fires immediately on the first poll without any additional delay.
    let past_deadline = tokio::time::Instant::now()
        .checked_sub(Duration::from_secs(5))
        .unwrap_or_else(tokio::time::Instant::now);
    let (tx2, mut rx2) = tokio::sync::oneshot::channel::<()>();
    let _h2 = room.after_at(past_deadline, move |_, _| {
        let _ = tx2.send(());
    });
    tokio::task::yield_now().await;
    assert!(
        rx2.try_recv().is_ok(),
        "already-elapsed deadline must fire immediately on first poll without extra delay"
    );
}

/// P1 #4 regression: a stale sibling snapshot for account A must not close metered sessions after a room
/// replaces its uplink and rebinds billing to account B.
#[tokio::test]
async fn stale_sibling_over_cap_does_not_evict_rebound_account() {
    let mut cfg = Config::default();
    cfg.accounting.meter = Meter {
        cap: 1024,
        ..Meter::default()
    };
    let relay = Relay::new(cfg, Wiring::default()).unwrap();
    let core = &relay.core;
    let node = "eeeeeeeeeeeeeeeeeeeeeeeeee";

    let ent_a = Arc::new(Entitlement {
        account_id: "acct-a".into(),
        node_id: node.into(),
        ..Entitlement::default()
    });
    let (up_a, _, _ha) = core
        .reserve(
            node,
            "192.0.2.4",
            Role::Node,
            false,
            true,
            SocketJwt::default(),
            Some(Arc::clone(&ent_a)),
            None,
        )
        .unwrap();
    let (room, _, _) = core.join(&up_a);
    let out_a = OutQueue::start(
        Box::new(Sink),
        Arc::clone(&up_a.abort),
        Duration::from_secs(10),
        None,
        None,
    );
    room.join(Arc::clone(&up_a), out_a);
    let _ = core.publish_room(&up_a, &room);
    let acct_a = {
        let mut st = room.lock();
        core.on_uplink_authed(&up_a, &mut st.billing, Some(&ent_a));
        st.billing.acct.clone().expect("room bound to acct-a")
    };

    // Now replace the uplink and rebind the room to account B, then attach a metered client under B.
    let ent_b = Arc::new(Entitlement {
        account_id: "acct-b".into(),
        node_id: node.into(),
        ..Entitlement::default()
    });
    let (up_b, _, _hb) = core
        .reserve(
            node,
            "192.0.2.4",
            Role::Node,
            false,
            true,
            SocketJwt::default(),
            Some(Arc::clone(&ent_b)),
            None,
        )
        .unwrap();
    let out_b = OutQueue::start(
        Box::new(Sink),
        Arc::clone(&up_b.abort),
        Duration::from_secs(10),
        None,
        None,
    );
    room.join(Arc::clone(&up_b), out_b);
    let _ = core.publish_room(&up_b, &room);
    {
        let mut st = room.lock();
        core.on_uplink_authed(&up_b, &mut st.billing, Some(&ent_b));
        st.uplink = Some(up_b.id);
    }

    let (cli_b, _, _hc) = core
        .reserve(
            node,
            "192.0.2.5",
            Role::Client,
            false,
            false,
            SocketJwt::default(),
            Some(ent_b),
            None,
        )
        .unwrap();
    let out_c = OutQueue::start(
        Box::new(Sink),
        Arc::clone(&cli_b.abort),
        Duration::from_secs(10),
        None,
        None,
    );
    room.join(Arc::clone(&cli_b), out_c);
    let _ = core.publish_room(&cli_b, &room);
    assert!(room.accept_client(cli_b.id), "client B admitted");

    // Stale sibling kick targeting acct_a arrives after room rebound to acct_b.
    room.over_cap_for_account(&acct_a);
    assert!(
        !room.lock().closed(cli_b.id),
        "metered client on account B must NOT be closed by a stale sibling kick for account A"
    );

    // Kick targeting the room's actual current account B DOES close cli_b.
    let acct_b = room.lock().billing.acct.clone().expect("acct-b");
    room.over_cap_for_account(&acct_b);
    assert!(
        room.lock().closed(cli_b.id),
        "metered client on account B must be closed when account B hits cap"
    );
}

/// P2 #5 regression: a failing `TrafficWriter` propagates `io::Error` into `Traffic`, incrementing `linesDropped`
/// and retrying the final summary rather than silently reporting success.
#[tokio::test]
async fn traffic_writer_io_errors_propagate_to_traffic_logger() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_w = Arc::clone(&attempts);
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_w = Arc::clone(&captured);
    let writer: crate::serve::TrafficWriter = Arc::new(move |bytes: &[u8]| {
        if attempts_w.fetch_add(1, Ordering::SeqCst) == 0 {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "simulated broken stderr",
            ))
        } else {
            captured_w
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(bytes).into_owned());
            Ok(())
        }
    });
    let relay = Relay::new(
        Config::default(),
        Wiring {
            traffic_writer: Some(writer),
            ..Wiring::default()
        },
    )
    .unwrap();
    relay.core.ensure_traffic_started();
    let tally = crate::accounting::SessionTally::new(
        &relay.core.env.traffic,
        "ffffffffffffffffffffffffff",
        false,
    );
    tally.add_to_node(42);
    tally.finish(crate::accounting::SessionEnd {
        answered: true,
        by: "client".into(),
        code: 1000,
        ..crate::accounting::SessionEnd::default()
    });
    relay.close().await;
    assert!(
        attempts.load(Ordering::SeqCst) >= 2,
        "failing first summary write must be retried by Traffic::stop"
    );
    let lines = captured.lock().unwrap();
    assert!(
        lines.iter().any(|l| l.contains(r#""linesDropped":1"#)),
        "retried summary must report linesDropped:1 after broken writer; got: {lines:?}"
    );
}

#[tokio::test]
async fn relay_readiness_tracks_memory_pressure_and_closing_without_changing_healthz() {
    use crate::readiness::RelayReadinessState;
    struct TogglePressure(Arc<std::sync::atomic::AtomicBool>);
    impl MemoryPressure for TogglePressure {
        fn tight(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
    }
    let tight = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let wiring = Wiring {
        memory_pressure: Some(Arc::new(TogglePressure(Arc::clone(&tight)))),
        ..Wiring::default()
    };
    let relay = Relay::new(Config::default(), wiring).unwrap();
    assert_eq!(relay.readiness().state, RelayReadinessState::Ready);
    tight.store(true, Ordering::SeqCst);
    assert_eq!(relay.readiness().state, RelayReadinessState::Overloaded);
    tight.store(false, Ordering::SeqCst);
    relay.close().await;
    assert_eq!(relay.readiness().state, RelayReadinessState::Closing);
}
