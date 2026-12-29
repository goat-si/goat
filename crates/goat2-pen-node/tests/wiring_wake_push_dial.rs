//! Regression tests for Wave 2 Batch 1 P1 #7:
//! - wiring `links.wakes()` to reset offline memory, relay winners, dial memory, and kick direct addrs
//! - persisting `DialMemory` across `Sessions::open_member` dials (instead of fresh per-race throwaway)
//! - bounding concurrent `push_loop` waves and coalescing triggers while a push wave is in flight
#![cfg(unix)]

#[path = "p2c_support.rs"]
mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::{Cancel, ManualClock};
use goat2_pen_net::conn::{BoxConn, Link as _, LinkError, close_code, pipe};
use goat2_pen_net::pathrace::offline_memory::OFFLINE_MAX_WAIT;
use goat2_pen_net::pathrace::runtime::PathDialer;
use goat2_pen_net::socket::NetEnv;
use goat2_pen_node::discovery::MdnsMode;
use goat2_pen_node::runtime::Daemon;
use goat2_pen_node::sessions::{Paths, Target};
use goat2_pen_node::wiring::{NodeLanes, NodeOptions};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::{Card, RecordFields, TYPE_ADDRS, TYPE_ADMIT};
use goat2_pen_proto::noise::{PqMode, ResponderHandshake, SessionPayload};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::mesh_file::MeshFile;
use support::*;
use tokio::sync::Notify;

/// Spawns an in-memory Noise responder for `peer_id` on `b` (one end of a `pipe`) so `Sessions::open_member`
/// completes a genuine kind 0x01 Noise_IK handshake without any external process.
fn spawn_noise_responder(channel: ChannelTag, peer_id: Arc<PenIdentity>, b: BoxConn) {
    tokio::spawn(async move {
        let Ok(m1) = b.recv().await else {
            return;
        };
        let Ok(hs) = ResponderHandshake::read_message1(
            channel,
            &peer_id,
            &peer_id.node_id(),
            &m1,
            PqMode::Off,
        ) else {
            return;
        };
        let mut eph = [0u8; 32];
        if goat2_pen_proto::identity::fill_random(&mut eph).is_err() {
            return;
        }
        let Ok((m2, pending)) = hs.write_message2(None, eph, None) else {
            return;
        };
        if b.send(&m2).await.is_err() {
            return;
        }
        // Read empty key-confirmation record.
        let Ok(confirm) = b.recv().await else {
            return;
        };
        let _ = pending.confirm(&[&confirm]);
        // Keep the pipe open until the initiator closes it.
        while b.recv().await.is_ok() {}
    });
}

struct DirectMemoryDialer {
    channel: ChannelTag,
    peer_id: Arc<PenIdentity>,
    answer_url: String,
    dialed: Mutex<Vec<String>>,
    /// When set, `answer_url` waits for another direct candidate to enter `dial_direct` before answering.
    wait_for_peer_dial: Mutex<Option<Arc<Notify>>>,
}

impl DirectMemoryDialer {
    fn take_dialed(&self) -> Vec<String> {
        std::mem::take(&mut *self.dialed.lock().unwrap())
    }

    fn clear_gate(&self) {
        *self.wait_for_peer_dial.lock().unwrap() = None;
    }
}

impl PathDialer for DirectMemoryDialer {
    fn dial_relay(
        &self,
        url: String,
        _node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dialed.lock().unwrap().push(url);
        Box::pin(async { std::future::pending().await })
    }

    fn dial_direct(
        &self,
        url: String,
        _node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dialed.lock().unwrap().push(url.clone());
        let answer = url == self.answer_url;
        let gate = self.wait_for_peer_dial.lock().unwrap().clone();
        if !answer && let Some(g) = &gate {
            g.notify_one();
        }
        let channel = self.channel;
        let peer_id = Arc::clone(&self.peer_id);
        Box::pin(async move {
            if !answer {
                return std::future::pending().await;
            }
            if let Some(g) = gate {
                g.notified().await;
            }
            let (a, b) = pipe();
            spawn_noise_responder(channel, peer_id, b);
            Ok(a)
        })
    }
}

struct BlockingPushDialer {
    in_flight: AtomicUsize,
    max_in_flight: AtomicUsize,
    total_dials: AtomicUsize,
    entered: Notify,
    release: Notify,
}

impl BlockingPushDialer {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            in_flight: AtomicUsize::new(0),
            max_in_flight: AtomicUsize::new(0),
            total_dials: AtomicUsize::new(0),
            entered: Notify::new(),
            release: Notify::new(),
        })
    }
}

struct SharedBlockingDialer(Arc<BlockingPushDialer>);

impl PathDialer for SharedBlockingDialer {
    fn dial_relay(
        &self,
        _url: String,
        _node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let cur = inner.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            inner.max_in_flight.fetch_max(cur, Ordering::SeqCst);
            inner.total_dials.fetch_add(1, Ordering::SeqCst);
            inner.entered.notify_waiters();
            inner.release.notified().await;
            inner.in_flight.fetch_sub(1, Ordering::SeqCst);
            Err(LinkError::closed(close_code::OFFLINE))
        })
    }

    fn dial_direct(
        &self,
        _url: String,
        _node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        Box::pin(async { Err(LinkError::Failed("unused".into())) })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wake_resets_offline_memory_and_relay_winners() {
    let s = scratch(&[]);
    let logs = Logs::default();
    let clock = ManualClock::new();
    let mut opts = options(&s, true, &logs);
    let (tx, rx) = tokio::sync::oneshot::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut node = NodeOptions::new(ChannelTag::Release, false);
    node.discovery.mdns = MdnsMode::Off;
    node.links.clock = clock.clone();
    node.net = NetEnv {
        clock: clock.clone(),
        ..NetEnv::system()
    };
    let lanes = NodeLanes::new(node);
    let sessions = lanes.sessions().sessions();
    let links = Arc::clone(lanes.links().links());
    let mut d = Daemon::new(opts).unwrap();
    lanes.install(&mut d).unwrap();
    let core = Arc::clone(d.core());

    // Seed relay winner, dial memory, and offline memory before sleep/wake.
    sessions.winners().note_winner("peer-wake", true);
    assert!(sessions.winners().relay_won_last("peer-wake"));
    sessions
        .dial_memory()
        .record("peer-wake", "", "ws://10.0.0.9:47021");
    assert_eq!(
        sessions.dial_memory().lookup("peer-wake", "").as_deref(),
        Some("ws://10.0.0.9:47021")
    );
    for _ in 0..2 {
        let dial = sessions
            .offline_memory()
            .dial("peer-wake", "pub-wake", OFFLINE_MAX_WAIT, "b1");
        let _ = dial.is_offline("https://r.example");
        dial.ended("https://r.example", close_code::OFFLINE);
        dial.end();
    }
    let check_before =
        sessions
            .offline_memory()
            .dial("peer-wake", "pub-wake", OFFLINE_MAX_WAIT, "b1");
    assert!(check_before.is_offline("https://r.example"));
    check_before.end();

    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();

    // Trigger a sleep/wake jump (> 10 s wall ahead of awake clock).
    let mut ticks = links.wake_ticks();
    sleepers(&clock, 1).await;
    clock.advance_wall(Duration::from_secs(60));
    clock.advance(Duration::from_secs(5));
    count(&mut ticks, 1).await;
    assert_eq!(*links.wakes().borrow(), 1);

    // Wiring wake loop must clear relay winners, dial memory, and offline memory.
    let wake_cleared = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if !sessions.winners().relay_won_last("peer-wake")
                && sessions.dial_memory().lookup("peer-wake", "").is_none()
            {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(
        wake_cleared.is_ok(),
        "wake must forget relay winners and dial memory via links.wakes()"
    );
    let check_after =
        sessions
            .offline_memory()
            .dial("peer-wake", "pub-wake", OFFLINE_MAX_WAIT, "b1");
    assert!(
        !check_after.is_offline("https://r.example"),
        "wake must reset offline memory via links.wakes()"
    );
    check_after.end();

    core.stop(goat2_pen_node::StopReason::Stopped);
    tokio::time::timeout(WAIT, task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sessions_open_member_persists_dial_memory_across_dials() {
    let s = scratch(&[]);
    let peer_id = Arc::new(PenIdentity::generate().unwrap());
    // Admit peer_id into the scratch mesh so Sessions::open_member admits the dial.
    {
        let mut mf = MeshFile::load(&s.home).unwrap().unwrap();
        let self_id = s.home.load_identity().unwrap().unwrap();
        let mut nonce = [0u8; 16];
        goat2_pen_proto::identity::fill_random(&mut nonce).unwrap();
        let card = Card::make(
            &peer_id,
            ChannelTag::Release,
            &mf.set.mesh_id,
            &self_id.node_id(),
            &b64::encode(&nonce),
            "peer-b",
        )
        .unwrap();
        let fields = RecordFields {
            card: Some(card),
            ..RecordFields::default()
        };
        mf.set
            .append(&self_id, TYPE_ADMIT, 1_700_000_000_100, &fields)
            .unwrap();
        mf.save(&s.home).unwrap();
    }

    let logs = Logs::default();
    let clock = ManualClock::new();
    let mut opts = options(&s, true, &logs);
    opts.pq_mode = PqMode::Off;
    let (tx, rx) = tokio::sync::oneshot::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut node = NodeOptions::new(ChannelTag::Release, false);
    node.discovery.mdns = MdnsMode::Off;
    node.net = NetEnv {
        clock: clock.clone(),
        ..NetEnv::system()
    };
    let lanes = NodeLanes::new(node);
    let sessions = lanes.sessions().sessions();
    let d1 = "ws://10.0.0.1:47021";
    let d2 = "ws://10.0.0.2:47021";
    let dialer = Arc::new(DirectMemoryDialer {
        channel: ChannelTag::Release,
        peer_id: Arc::clone(&peer_id),
        answer_url: d2.to_owned(),
        dialed: Mutex::new(Vec::new()),
        wait_for_peer_dial: Mutex::new(Some(Arc::new(Notify::new()))),
    });
    sessions.set_dialer(Arc::clone(&dialer) as _);

    let mut d = Daemon::new(opts).unwrap();
    lanes.install(&mut d).unwrap();
    let core = Arc::clone(d.core());
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();

    let target = Target {
        node_id: peer_id.node_id(),
        noise_pub: *peer_id.noise_pub(),
    };
    let paths = Paths {
        direct: vec![d1.to_owned(), d2.to_owned()],
        relays: vec!["https://r.example".to_owned()],
        fallback: Vec::new(),
    };
    let payload = SessionPayload::service("echo", false);

    // Dial 1 (cold): dials both direct candidates; d2 answers and must be recorded in Sessions' shared DialMemory.
    let opened1 = sessions
        .open_member(&core, &target, payload.clone(), &paths, &Cancel::new())
        .await
        .expect("dial 1");
    assert_eq!(opened1.url, d2);
    opened1.session.close(close_code::NORMAL).await;
    let first_dialed = dialer.take_dialed();
    assert!(first_dialed.contains(&d1.to_owned()) && first_dialed.contains(&d2.to_owned()));

    // Dial 2 (warm): DialMemory persisted across open_member calls -> ONLY d2 is dialed (d1 stays undialed)!
    dialer.clear_gate();
    let opened2 = sessions
        .open_member(&core, &target, payload, &paths, &Cancel::new())
        .await
        .expect("dial 2");
    assert_eq!(opened2.url, d2);
    opened2.session.close(close_code::NORMAL).await;
    let second_dialed = dialer.take_dialed();
    assert_eq!(
        second_dialed,
        vec![d2.to_owned()],
        "DialMemory must persist across open_member calls so stale d1 is not redialed"
    );

    core.stop(goat2_pen_node::StopReason::Stopped);
    tokio::time::timeout(WAIT, task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn push_loop_bounds_concurrent_waves_and_coalesces_triggers() {
    let s = scratch(&["https://r.example".to_owned()]);
    let peer_id = Arc::new(PenIdentity::generate().unwrap());
    let self_id = Arc::new(s.home.load_identity().unwrap().unwrap());
    {
        let mut mf = MeshFile::load(&s.home).unwrap().unwrap();
        let mut nonce = [0u8; 16];
        goat2_pen_proto::identity::fill_random(&mut nonce).unwrap();
        let card = Card::make(
            &peer_id,
            ChannelTag::Release,
            &mf.set.mesh_id,
            &self_id.node_id(),
            &b64::encode(&nonce),
            "peer-b",
        )
        .unwrap();
        let fields = RecordFields {
            card: Some(card),
            ..RecordFields::default()
        };
        mf.set
            .append(&self_id, TYPE_ADMIT, 1_700_000_000_100, &fields)
            .unwrap();
        mf.save(&s.home).unwrap();
    }

    let logs = Logs::default();
    let mut opts = options(&s, true, &logs);
    let (tx, rx) = tokio::sync::oneshot::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut node = NodeOptions::new(ChannelTag::Release, false);
    node.discovery.mdns = MdnsMode::Off;
    let lanes = NodeLanes::new(node);
    let blocking = BlockingPushDialer::new();
    lanes
        .sessions()
        .sessions()
        .set_dialer(Arc::new(SharedBlockingDialer(Arc::clone(&blocking))));
    let mut d = Daemon::new(opts).unwrap();
    lanes.install(&mut d).unwrap();
    let core = Arc::clone(d.core());
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();

    // Commit 5 consecutive addrs records -> 5 ViewChanged triggers with increasing addrs_n while wave 1 is blocked.
    for i in 1..=5i64 {
        let addr = format!("10.0.0.{i}:47021");
        let id = Arc::clone(&self_id);
        core.commit_mesh(move |mf| {
            let fields = RecordFields {
                addrs: Some(vec![addr]),
                ..RecordFields::default()
            };
            mf.set
                .append(&id, TYPE_ADDRS, 1_700_000_000_200 + i, &fields)
                .map_err(|e| e.to_string())
        })
        .unwrap();
        if i == 1 {
            // Wait until wave 1 is actively inside the dialer before firing the remaining 4 triggers.
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let n = blocking.entered.notified();
                    if blocking.in_flight.load(Ordering::SeqCst) >= 1 {
                        return;
                    }
                    n.await;
                }
            })
            .await
            .expect("wave 1 started");
        }
    }
    // Give push_loop a moment to process all 4 queued ViewChanged events while wave 1 is still blocked.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        blocking.max_in_flight.load(Ordering::SeqCst),
        1,
        "push_loop must never spawn concurrent push_all waves"
    );

    // Release wave 1 -> exactly 1 coalesced follow-up wave must start.
    blocking.release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let n = blocking.entered.notified();
            if blocking.total_dials.load(Ordering::SeqCst) >= 2 {
                return;
            }
            n.await;
        }
    })
    .await
    .expect("coalesced follow-up wave started");
    assert_eq!(
        blocking.max_in_flight.load(Ordering::SeqCst),
        1,
        "follow-up wave must still run single-flight"
    );
    // Release wave 2 and confirm no 3rd wave spawns.
    blocking.release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), async {
        while blocking.in_flight.load(Ordering::SeqCst) > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        blocking.total_dials.load(Ordering::SeqCst),
        2,
        "5 rapid triggers while wave 1 is in flight must coalesce to exactly 2 total waves"
    );

    core.stop(goat2_pen_node::StopReason::Stopped);
    tokio::time::timeout(WAIT, task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
