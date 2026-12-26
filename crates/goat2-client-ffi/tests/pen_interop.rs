//! The Rust phone transport (`PenTransportManager`) against a real `goat2-pen` daemon and real relays (design
//! "Go/Rust interop harness", L1-D; both ends are Rust since Phase 4c; failback L1-C). Unix only: the daemon's control socket is AF_UNIX here.
#![cfg(unix)]

mod pen_support;

use goat2_client_ffi::{
    PenChannel, PenCloseEvent, PenIdentityKeys, PenListenerError, PenOpenOptions, PenPathKind,
    PenPqMode, PenSocketListener, PenTransportConfig, PenTransportError, PenTransportManager,
    pen_new_identity,
};
use goat2_mobile_transport::pen::failback::manual::ManualClock;
use goat2_mobile_transport::pen::failback::{
    FailbackClock, REDIAL_CLOSE_CODE, REDIAL_REASON, WsRelayProber,
};
use pen_support::{
    EchoService, GatedProxy, Node, NodeOptions, Registration, Relay, Root, poll_until,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(20);

#[derive(Debug)]
enum Ev {
    Open(PenPathKind),
    Text(String),
    Close(PenCloseEvent),
}

struct Listener(Mutex<mpsc::Sender<Ev>>);

impl Listener {
    fn send(&self, ev: Ev) {
        let _ = self.0.lock().unwrap().send(ev);
    }
}

impl PenSocketListener for Listener {
    fn on_open(
        &self,
        _id: String,
        _generation: u64,
        path: PenPathKind,
    ) -> Result<(), PenListenerError> {
        self.send(Ev::Open(path));
        Ok(())
    }
    fn on_text_frame(
        &self,
        _id: String,
        _generation: u64,
        text: String,
    ) -> Result<(), PenListenerError> {
        self.send(Ev::Text(text));
        Ok(())
    }
    fn on_binary_frame(
        &self,
        _id: String,
        _generation: u64,
        _data: Vec<u8>,
    ) -> Result<(), PenListenerError> {
        Ok(())
    }
    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        self.send(Ev::Close(event));
        Ok(())
    }
}

fn config(channel: PenChannel, pq: PenPqMode) -> PenTransportConfig {
    PenTransportConfig {
        channel,
        pq_mode: pq,
        allow_loopback_direct: true,
        enforce_relay_allowlist: false,
        ..PenTransportConfig::default()
    }
}

/// One phone socket of a test.
struct Sock {
    id: String,
    rx: mpsc::Receiver<Ev>,
}

static NEXT: AtomicU64 = AtomicU64::new(1);

fn open(
    mgr: &PenTransportManager,
    phone: &PenIdentityKeys,
    node: &Node,
    relays: Vec<String>,
    direct: Vec<String>,
) -> Sock {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let id = format!("s{n}");
    let (tx, rx) = mpsc::channel();
    mgr.open_socket(
        PenOpenOptions {
            socket_id: id.clone(),
            generation: n,
            node_id: node.node_id.clone(),
            remote_noise_pub_b64: node.noise_pub_b64.clone(),
            local_noise_key_b64: phone.noise_key_b64.clone(),
            local_sign_key_b64: phone.sign_key_b64.clone(),
            relays,
            fallback_relays: Vec::new(),
            direct,
            service: "goat2".into(),
            ws_path: "/ws".into(),
            timeout_ms: 15_000,
        },
        Arc::new(Listener(Mutex::new(tx))),
    )
    .expect("open_socket accepted");
    Sock { id, rx }
}

impl Sock {
    fn next(&self) -> Ev {
        self.rx
            .recv_timeout(WAIT)
            .expect("a socket event within 20 s")
    }

    fn opened(&self) -> PenPathKind {
        match self.next() {
            Ev::Open(path) => path,
            other => panic!("socket {} did not open: {other:?}", self.id),
        }
    }

    fn closed(&self) -> PenCloseEvent {
        loop {
            match self.next() {
                Ev::Close(ev) => return ev,
                Ev::Open(_) => panic!("socket {} opened where it must not", self.id),
                Ev::Text(_) => {}
            }
        }
    }

    fn echo(&self, mgr: &PenTransportManager, text: &str) {
        mgr.send_text(self.id.clone(), text.to_owned())
            .expect("send");
        match self.next() {
            Ev::Text(back) => assert!(
                back == text,
                "echo of {} bytes came back as {} bytes",
                text.len(),
                back.len()
            ),
            other => panic!("no echo: {other:?}"),
        }
    }
}

/// A relay, a node on it (optionally with a direct listener), the echo service and the goat2 registration.
struct World {
    _root: Root,
    relay: Relay,
    node: Node,
    service: EchoService,
    reg: Option<Registration>,
}

fn world(direct: bool, register: bool) -> World {
    let root = Root::new();
    let relay = Relay::start(&root);
    let node = Node::start(
        &root,
        "n",
        &NodeOptions {
            relays: vec![relay.url()],
            direct,
            ..NodeOptions::default()
        },
    );
    node.wait_uplinks(&[relay.url()]);
    let service = EchoService::start();
    let reg = register.then(|| node.register_goat2(&service));
    World {
        _root: root,
        relay,
        node,
        service,
        reg,
    }
}

fn phone() -> PenIdentityKeys {
    pen_new_identity().expect("phone identity")
}

fn list(reg: &mut Registration, phones: &[&PenIdentityKeys], vouch: bool) {
    let clients: Vec<(String, String)> = phones
        .iter()
        .map(|p| (p.node_id.clone(), p.noise_pub_b64.clone()))
        .collect();
    reg.set_clients(&clients);
    if vouch {
        reg.vouch();
    }
}

#[test]
fn a_listed_phone_reaches_its_service_through_a_real_relay() {
    let mut w = world(false, true);
    let p = phone();
    list(w.reg.as_mut().unwrap(), &[&p], true);
    let mgr = PenTransportManager::new(config(PenChannel::Release, PenPqMode::Prefer)).unwrap();
    let s = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
    assert_eq!(s.opened(), PenPathKind::Relay);
    assert_eq!(
        mgr.socket_relay(&s.id),
        Some(w.relay.url()),
        "the session keeps its relay"
    );
    s.echo(&mgr, "hello");
    // 5 MiB through the relay: crosses the 64 KiB relay ACKs, the 512 KiB stream credit and a 4 MiB relay window.
    let big = "x".repeat(1 << 20);
    for _ in 0..5 {
        s.echo(&mgr, &big);
    }
    // The node delivered the stream as the listed client this phone is.
    let j = w.service.deliveries.lock().unwrap()[0].clone();
    assert_eq!(j["client"]["noisePub"], p.noise_pub_b64.as_str(), "{j}");
    assert_eq!(j["client"]["id"], p.node_id.as_str(), "{j}");
    assert_eq!(j["self"], w.node.node_id.as_str());
    assert_eq!(j["stream"], "goat2");
    mgr.close_socket(s.id.clone(), 1000, String::new())
        .expect("close");
    let ev = s.closed();
    assert_eq!(ev.code, 1000, "{ev:?}");
    mgr.shutdown();
}

#[test]
fn a_listed_phone_reaches_its_service_on_the_direct_listener() {
    let mut w = world(true, true);
    let p = phone();
    list(w.reg.as_mut().unwrap(), &[&p], true);
    let direct = w.node.direct_addr();
    let mgr = PenTransportManager::new(config(PenChannel::Release, PenPqMode::Prefer)).unwrap();
    let s = open(&mgr, &p, &w.node, Vec::new(), vec![direct]);
    assert_eq!(s.opened(), PenPathKind::Direct);
    assert_eq!(mgr.socket_relay(&s.id), None);
    s.echo(&mgr, "over the direct listener");
    mgr.shutdown();
}

#[test]
fn a_race_of_relay_and_direct_ends_on_one_path() {
    let mut w = world(true, true);
    let p = phone();
    list(w.reg.as_mut().unwrap(), &[&p], true);
    let direct = w.node.direct_addr();
    let mgr = PenTransportManager::new(config(PenChannel::Release, PenPqMode::Prefer)).unwrap();
    // Direct gets its head start and wins on loopback; the relay candidate is cancelled or closed unconfirmed.
    for _ in 0..3 {
        let s = open(&mgr, &p, &w.node, vec![w.relay.url()], vec![direct.clone()]);
        assert_eq!(s.opened(), PenPathKind::Direct);
        s.echo(&mgr, "one path");
        mgr.close_socket(s.id.clone(), 1000, String::new()).unwrap();
        assert_eq!(s.closed().code, 1000);
    }
    assert_eq!(
        w.service.deliveries.lock().unwrap().len(),
        3,
        "one delivery per socket, never two"
    );
    mgr.shutdown();
}

#[test]
fn the_node_explains_an_unlisted_phone() {
    let mut w = world(false, true);
    let listed = phone();
    list(w.reg.as_mut().unwrap(), &[&listed], true);
    let stranger = phone();
    let mgr = PenTransportManager::new(config(PenChannel::Release, PenPqMode::Prefer)).unwrap();
    let s = open(&mgr, &stranger, &w.node, vec![w.relay.url()], Vec::new());
    let ev = s.closed();
    assert_eq!(ev.code, 4401, "{ev:?}");
    assert_eq!(ev.refusal_reason.as_deref(), Some("unlisted"), "{ev:?}");
    assert!(w.service.deliveries.lock().unwrap().is_empty());
    mgr.shutdown();
}

#[test]
fn the_node_explains_a_missing_registration() {
    let w = world(false, false);
    let p = phone();
    let mgr = PenTransportManager::new(config(PenChannel::Release, PenPqMode::Prefer)).unwrap();
    let s = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
    let ev = s.closed();
    assert_eq!(ev.code, 4401, "{ev:?}");
    assert_eq!(ev.refusal_reason.as_deref(), Some("unregistered"), "{ev:?}");
    mgr.shutdown();
}

#[test]
fn a_list_nobody_vouched_for_refuses_without_an_explanation() {
    let mut w = world(false, true);
    let listed = phone();
    list(w.reg.as_mut().unwrap(), &[&listed], false);
    let stranger = phone();
    let mgr = PenTransportManager::new(config(PenChannel::Release, PenPqMode::Prefer)).unwrap();
    let s = open(&mgr, &stranger, &w.node, vec![w.relay.url()], Vec::new());
    let ev = s.closed();
    assert_eq!(ev.code, 4401, "{ev:?}");
    assert_eq!(
        ev.refusal_reason, None,
        "only a vouched list explains a refusal: {ev:?}"
    );
    mgr.shutdown();
}

#[test]
fn a_dev_phone_never_reaches_a_release_node() {
    let mut w = world(true, true);
    let p = phone();
    list(w.reg.as_mut().unwrap(), &[&p], true);
    let direct = w.node.direct_addr();
    let mgr = PenTransportManager::new(config(PenChannel::Dev, PenPqMode::Prefer)).unwrap();
    for (relays, directs) in [
        (vec![w.relay.url()], Vec::new()),
        (Vec::new(), vec![direct]),
    ] {
        let s = open(&mgr, &p, &w.node, relays, directs);
        let ev = s.closed();
        assert_ne!(ev.code, 1000, "{ev:?}");
        assert_eq!(
            ev.refusal_reason, None,
            "a channel mismatch is never an explained refusal: {ev:?}"
        );
    }
    assert!(
        w.service.deliveries.lock().unwrap().is_empty(),
        "a Dev phone got a delivery"
    );
    mgr.shutdown();
}

#[test]
fn a_classical_phone_reaches_a_node_that_prefers_pq_and_not_one_that_requires_it() {
    let mut w = world(false, true);
    let p = phone();
    list(w.reg.as_mut().unwrap(), &[&p], true);
    let classical = PenTransportManager::new(config(PenChannel::Release, PenPqMode::Off)).unwrap();
    let s = open(&classical, &p, &w.node, vec![w.relay.url()], Vec::new());
    assert_eq!(s.opened(), PenPathKind::Relay);
    s.echo(&classical, "classical");

    let root = Root::new();
    let relay = Relay::start(&root);
    let strict = Node::start(
        &root,
        "strict",
        &NodeOptions {
            relays: vec![relay.url()],
            require_pq: true,
            ..NodeOptions::default()
        },
    );
    strict.wait_uplinks(&[relay.url()]);
    let service = EchoService::start();
    let mut reg = strict.register_goat2(&service);
    list(&mut reg, &[&p], true);
    let s = open(&classical, &p, &strict, vec![relay.url()], Vec::new());
    let ev = s.closed();
    assert_eq!(
        ev.code, 4400,
        "a PQ-only node closes a classical session 4400: {ev:?}"
    );
    assert_eq!(ev.refusal_reason, None);
    let hybrid = PenTransportManager::new(config(PenChannel::Release, PenPqMode::Require)).unwrap();
    let s = open(&hybrid, &p, &strict, vec![relay.url()], Vec::new());
    assert_eq!(s.opened(), PenPathKind::Relay);
    s.echo(&hybrid, "hybrid");
    classical.shutdown();
    hybrid.shutdown();
}

#[test]
fn losing_the_relay_ends_the_socket_and_the_next_dial_takes_the_other_relay() {
    let root = Root::new();
    let a = Relay::start(&root);
    let b = Relay::start(&root);
    let (a_url, b_url) = (a.url(), b.url());
    let node = Node::start(
        &root,
        "n",
        &NodeOptions {
            relays: vec![a_url.clone(), b_url.clone()],
            ..NodeOptions::default()
        },
    );
    node.wait_uplinks(&[a_url.clone(), b_url.clone()]);
    let service = EchoService::start();
    let mut reg = node.register_goat2(&service);
    let p = phone();
    list(&mut reg, &[&p], true);
    let mgr = PenTransportManager::new(config(PenChannel::Release, PenPqMode::Prefer)).unwrap();
    let s = open(
        &mgr,
        &p,
        &node,
        vec![a_url.clone(), b_url.clone()],
        Vec::new(),
    );
    assert_eq!(s.opened(), PenPathKind::Relay);
    assert_eq!(
        mgr.socket_relay(&s.id),
        Some(a_url.clone()),
        "the primary relay wins its head start"
    );
    a.stop();
    let ev = s.closed();
    assert!(!ev.clean, "a lost relay is not a clean close: {ev:?}");
    let s = open(&mgr, &p, &node, vec![a_url, b_url.clone()], Vec::new());
    assert_eq!(s.opened(), PenPathKind::Relay);
    assert_eq!(mgr.socket_relay(&s.id), Some(b_url));
    s.echo(&mgr, "on the other relay");
    mgr.shutdown();
}

fn w_stall(service: &EchoService) {
    service.stall.store(true, Ordering::Release);
}

/// Waits until the scheduler armed a sleep after it had armed `before` (it decided on the last probe).
fn rearmed(clock: &ManualClock, before: u64) {
    poll_until("the failback scheduler to sleep again", || {
        (clock.armed_total() > before && clock.armed() > 0).then_some(())
    });
}

#[test]
fn a_socket_on_the_fallback_relay_moves_to_the_primary_once_it_carries_the_node_twice() {
    let root = Root::new();
    let a = Relay::start(&root);
    let b = Relay::start(&root);
    // The node reaches A only through a proxy the test opens later; its uplink to B is never touched.
    let gate = GatedProxy::start(&a.addr);
    let node = Node::start(
        &root,
        "n",
        &NodeOptions {
            relays: vec![gate.url(), b.url()],
            ..NodeOptions::default()
        },
    );
    node.wait_uplinks(&[b.url()]);
    let service = EchoService::start();
    let mut reg = node.register_goat2(&service);
    let p = phone();
    list(&mut reg, &[&p], true);

    let clock = Arc::new(ManualClock::new());
    let mgr = PenTransportManager::with_failback(
        config(PenChannel::Release, PenPqMode::Prefer),
        Arc::clone(&clock) as Arc<dyn FailbackClock>,
        Arc::new(WsRelayProber),
    )
    .unwrap();
    let relays = vec![a.url(), b.url()];

    // A (the primary) has no uplink for the node and closes 4404, so the socket lands on B.
    let s = open(&mgr, &p, &node, relays.clone(), Vec::new());
    assert_eq!(s.opened(), PenPathKind::Relay);
    assert_eq!(mgr.socket_relay(&s.id), Some(b.url()));
    // The watch starts right after on_open returns.
    poll_until("the failback watch", || {
        (mgr.failback_watched_nodes() == 1).then_some(())
    });
    poll_until("the first failback timer", || {
        (clock.armed() > 0).then_some(())
    });
    let first = clock.next_deadline().unwrap();
    assert!(
        first >= Duration::from_secs(60),
        "first probe after {first:?}"
    );

    // Probe 1: A still lacks the node. No move.
    let before = clock.armed_total();
    assert!(clock.advance_to_next());
    rearmed(&clock, before);
    s.echo(&mgr, "still on B");

    // The node's uplink to A comes up.
    gate.open();
    node.wait_uplinks(&[gate.url(), b.url()]);

    // Probe 2: good, but one good answer is not enough.
    let before = clock.armed_total();
    assert!(clock.advance_to_next());
    rearmed(&clock, before);
    assert!(
        s.rx.try_recv().is_err(),
        "the socket moved after one good probe"
    );
    s.echo(&mgr, "one good probe");

    // The service stops reading and the phone sends until its outbound queue is full: the socket's writer is then
    // stuck behind flow control and full buffers when the move comes. The move must still end the socket with 4000
    // at once, not after the 15 s write timeout with 1006.
    w_stall(&service);
    let big = "y".repeat(1 << 20);
    // Stuck means 40 polls in a row (about a second) find the queue full: a writer that moved one 1 MiB frame
    // would have made room for the next.
    let (mut queued, mut full_polls) = (0usize, 0u32);
    poll_until("the phone's writer to stall behind the peer", || {
        loop {
            match mgr.send_text(s.id.clone(), big.clone()) {
                Ok(()) => {
                    queued += 1;
                    full_polls = 0;
                    assert!(
                        queued < 512,
                        "512 MiB went out with the peer reading nothing"
                    );
                }
                Err(PenTransportError::QueueFull { .. }) => {
                    full_polls += 1;
                    return (full_polls >= 40).then_some(());
                }
                Err(e) => panic!("send failed: {e:?}"),
            }
        }
    });
    // Probe 3: good again: the socket closes with the redial code.
    assert!(clock.advance_to_next());
    let moved_at = std::time::Instant::now();
    let ev = s.closed();
    assert!(
        moved_at.elapsed() < Duration::from_secs(5),
        "the move waited {:?} for a stuck writer",
        moved_at.elapsed()
    );
    assert_eq!(ev.code, REDIAL_CLOSE_CODE, "{ev:?}");
    assert_eq!(ev.reason, REDIAL_REASON);
    assert_eq!(ev.refusal_reason, None);
    poll_until("the schedule to end with its socket", || {
        (mgr.failback_watched_nodes() == 0).then_some(())
    });

    // The app dials again and lands on the primary; nothing is watched there.
    service.stall.store(false, Ordering::Release);
    let s = open(&mgr, &p, &node, relays, Vec::new());
    assert_eq!(s.opened(), PenPathKind::Relay);
    assert_eq!(mgr.socket_relay(&s.id), Some(a.url()));
    assert_eq!(mgr.failback_watched_nodes(), 0);
    s.echo(&mgr, "on the primary");
    mgr.shutdown();
}
