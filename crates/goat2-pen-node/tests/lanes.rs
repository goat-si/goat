//! The contracts lanes P2-B to P2-F attach to, driven by test lanes from outside the crate: op registration and the
//! verified-only rule, features, tasks and their drain, the dial pool hand-over with pipelined bytes, the control slot
//! cap, the snapshot watcher cap, and the zero-relay gate with and without a link driver.
#![cfg(unix)]

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use goat2_pen_node::control::{OpCall, OpFuture};
use goat2_pen_node::runtime::ports::{LinkDriver, ReachPolicy, RelayPlan};
use goat2_pen_node::{Core, Install, Lane, StopReason};

#[derive(Default)]
struct Fake {
    started: Arc<AtomicBool>,
    drained: Arc<AtomicBool>,
}

fn echo(call: OpCall) -> OpFuture {
    Box::pin(async move {
        let mut conn = call.conn;
        let _ = conn.write(b"{\"echo\":true}\n").await;
    })
}

fn dial(call: OpCall) -> OpFuture {
    Box::pin(async move {
        let mut conn = call.conn;
        if !conn.take_dial_slot(call.core.dial_slots()) {
            let _ = conn
                .write(b"{\"error\":\"too many service streams\"}\n")
                .await;
            return;
        }
        assert!(!conn.holds_control_slot());
        let _ = conn.write(b"{\"t\":\"ready\"}\n").await;
        let mut parts = conn.into_parts();
        // bytes the client sent behind the request line reach the stream
        if let Ok(l) = parts.reader.read_line(64, WAIT).await {
            let _ = parts.writer.write(&l).await;
        }
        parts.reader.gone().await;
    })
}

impl Lane for Fake {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.op("fake.echo", Arc::new(echo))?;
        at.op("fake.dial", Arc::new(dial))?;
        assert!(
            at.op("status", Arc::new(echo)).is_err(),
            "built-in ops stay P2-A's"
        );
        assert!(
            at.op("fake.echo", Arc::new(echo)).is_err(),
            "one handler per op"
        );
        at.advertise("fake/1");
        let (started, drained) = (Arc::clone(&self.started), Arc::clone(&self.drained));
        at.task(Box::new(move |_core, mut stop| {
            Box::pin(async move {
                started.store(true, Ordering::SeqCst);
                stop.stopped().await;
                drained.store(true, Ordering::SeqCst);
            })
        }));
        Ok(())
    }
}

#[tokio::test]
async fn lane_ops_features_and_tasks() {
    let s = scratch(&[]);
    let lane = Fake::default();
    let mut o = s.options();
    // a stop that waited for the drain bound would miss WAIT: every handler and task must end on the stop itself
    o.limits = limits(|l| l.drain = Duration::from_secs(60));
    let d = start(&s, o, &[&lane]).await;
    assert_eq!(
        call_verified(&s.sock(), b"{\"op\":\"fake.echo\"}\n").await,
        b"{\"echo\":true}\n"
    );
    assert_eq!(
        call(&s.sock(), b"{\"op\":\"fake.echo\"}\n").await,
        b"{\"echo\":true}\n"
    );
    let mut c = Client::connect(&s.sock()).await;
    c.send(CHECK).await;
    assert_eq!(c.json().await["features"], serde_json::json!(["fake/1"]));
    let st: serde_json::Value =
        serde_json::from_slice(&call(&s.sock(), b"{\"op\":\"status\"}\n").await).unwrap();
    assert_eq!(st["features"], serde_json::json!(["fake/1"]));
    until(|| lane.started.load(Ordering::SeqCst)).await;
    assert_eq!(
        call_verified(&s.sock(), b"{\"op\":\"stop\"}\n").await,
        b"{\"ok\":true}\n"
    );
    assert_eq!(
        tokio::time::timeout(WAIT, d.task).await.unwrap().unwrap(),
        Ok(StopReason::Stopped)
    );
    assert!(
        lane.drained.load(Ordering::SeqCst),
        "shutdown waits for lane tasks"
    );
}

#[tokio::test]
async fn dials_take_the_dial_pool_and_free_the_control_slot() {
    let s = scratch(&[]);
    let mut o = s.options();
    o.limits = limits(|l| {
        l.conn_cap = 1;
        l.dial_cap = 1;
    });
    let lane = Fake::default();
    let _d = start(&s, o, &[&lane]).await;
    let mut a = Client::verified(&s.sock()).await;
    a.send(b"{\"op\":\"fake.dial\"}\nhello\n").await;
    assert_eq!(a.line().await, b"{\"t\":\"ready\"}\n");
    assert_eq!(
        a.line().await,
        b"hello\n",
        "pipelined bytes are handed over"
    );
    // the one control slot is free again although the dial runs
    assert!(
        call(&s.sock(), b"{\"op\":\"status\"}\n")
            .await
            .starts_with(b"{\"impl\"")
    );
    // the dial pool is full
    assert_eq!(
        call_verified(&s.sock(), b"{\"op\":\"fake.dial\"}\n").await,
        b"{\"error\":\"too many service streams\"}\n"
    );
    // an idle connection holds the one control slot: the next is closed at once
    let idle = Client::connect(&s.sock()).await;
    let mut over = Client::connect(&s.sock()).await;
    assert!(
        over.line().await.is_empty(),
        "over the cap: closed without an answer"
    );
    drop(idle);
    // the slot comes back once the idle connection is gone
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if call(&s.sock(), b"{\"op\":\"status\"}\n")
            .await
            .starts_with(b"{\"impl\"")
        {
            break;
        }
        // discipline-allow: test-wall-clock bound of the poll below (the daemon reported ready before it starts)
        assert!(tokio::time::Instant::now() < deadline);
        // discipline-allow: test-fixed-sleep bounded poll for the freed slot, never a sleep then read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn snapshot_watchers_are_capped() {
    let s = scratch(&[]);
    let mut o = s.options();
    o.limits = limits(|l| l.snapshot_watchers = 2);
    let _d = start(&s, o, &[]).await;
    let mut held = Vec::new();
    for _ in 0..2 {
        let mut c = Client::connect(&s.sock()).await;
        c.send(b"{\"op\":\"watch.snapshot\"}\n").await;
        assert!(
            c.line()
                .await
                .starts_with(b"{\"impl\":\"rust\",\"t\":\"snapshot\"")
        );
        held.push(c);
    }
    assert_eq!(
        call(&s.sock(), b"{\"op\":\"watch.snapshot\"}\n").await,
        b"{\"error\":\"too many snapshot watchers\"}\n"
    );
}

#[derive(Default)]
struct Links {
    plans: Mutex<Vec<RelayPlan>>,
    stops: AtomicUsize,
}

impl LinkDriver for Links {
    fn start(&self, _core: &Arc<Core>, plan: &RelayPlan) {
        self.plans.lock().unwrap().push(plan.clone());
    }
    fn stop(&self, _core: &Arc<Core>, _why: &str) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }
}

struct Reached;

impl ReachPolicy for Reached {
    fn meant_to_be_reached(&self, _core: &Core) -> bool {
        true
    }
}

struct WithLinks(Arc<Links>, bool);

impl Lane for WithLinks {
    fn name(&self) -> &'static str {
        "links"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        if self.1 {
            at.reach(Arc::new(Reached));
        }
        at.links(Arc::clone(&self.0) as Arc<dyn LinkDriver>)
    }
}

struct OnlyReach;

impl Lane for OnlyReach {
    fn name(&self) -> &'static str {
        "reach"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.reach(Arc::new(Reached));
        Ok(())
    }
}

#[tokio::test]
async fn the_zero_relay_gate_and_the_link_driver() {
    // gate open (meant to be reached), relays, no driver: refused, never a fake "connecting"
    let s = scratch(&["https://relay.example"]);
    let mut d = goat2_pen_node::Daemon::new(s.options()).unwrap();
    d.install(&OnlyReach).unwrap();
    let e = d.run(std::future::pending()).await.unwrap_err().to_string();
    assert!(
        e.starts_with("goat2-pen-rust cannot open relay uplinks yet"),
        "{e}"
    );
    assert!(!s.sock().exists() && !s.path("daemon.lock").exists());
    // --zero-relay-anonymous off, no relays: runs, nothing to open
    let s = scratch(&[]);
    let mut o = s.options();
    o.zero_relay_anonymous = false;
    let d = start(&s, o, &[]).await;
    assert_eq!(d.core.relays().uplink_state(), "stopped");
    // strict entitlement keeps the gate closed even for a node meant to be reached
    let s = scratch(&["https://relay.example"]);
    let mut o = s.options();
    o.strict_relay_entitlement = true;
    let d = start(&s, o, &[&OnlyReach]).await;
    assert_eq!(d.core.relays().uplink_state(), "anonymous");
    // with a driver, the plan's slots open as connecting and the driver's states are published
    let s = scratch(&["https://relay.example"]);
    let links = Arc::new(Links::default());
    let d = start(&s, s.options(), &[&WithLinks(Arc::clone(&links), true)]).await;
    assert_eq!(
        links.plans.lock().unwrap()[0].configured,
        vec!["https://relay.example".to_owned()]
    );
    let mut c = Client::connect(&s.sock()).await;
    c.send(b"{\"op\":\"watch.snapshot\"}\n").await;
    assert!(
        String::from_utf8(c.line().await)
            .unwrap()
            .contains("\"uplink\":\"connecting\"")
    );
    let generation = links.plans.lock().unwrap()[0].generation;
    d.core
        .set_uplink("https://relay.example", generation - 1, "up");
    d.core.set_uplink("https://relay.example", generation, "up");
    assert!(
        String::from_utf8(c.line().await)
            .unwrap()
            .contains("\"uplink\":\"up\"")
    );
    let st: serde_json::Value =
        serde_json::from_slice(&call(&s.sock(), b"{\"op\":\"status\"}\n").await).unwrap();
    assert_eq!(st["uplink"], "up");
    assert_eq!(
        call_verified(&s.sock(), b"{\"op\":\"stop\"}\n").await,
        b"{\"ok\":true}\n"
    );
    tokio::time::timeout(WAIT, d.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        links.stops.load(Ordering::SeqCst) >= 1,
        "the driver is stopped with the daemon"
    );
}

/// A driver whose start waits for the test, and the order of what it was told.
#[derive(Default)]
struct Paused {
    log: Mutex<Vec<&'static str>>,
    entered: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl LinkDriver for Paused {
    fn start(&self, _core: &Arc<Core>, _plan: &RelayPlan) {
        self.log.lock().unwrap().push("start");
        if let Some(tx) = self.entered.lock().unwrap().take() {
            let _ = tx.send(());
            if let Some(rx) = self.release.lock().unwrap().take() {
                let _ = rx.recv();
            }
        }
    }
    fn stop(&self, _core: &Arc<Core>, _why: &str) {
        self.log.lock().unwrap().push("stop");
    }
}

struct Flip(Arc<AtomicBool>);

impl ReachPolicy for Flip {
    fn meant_to_be_reached(&self, _core: &Core) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

struct PausedLane(Arc<Paused>, Arc<AtomicBool>);

impl Lane for PausedLane {
    fn name(&self) -> &'static str {
        "paused"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.reach(Arc::new(Flip(Arc::clone(&self.1))));
        at.links(Arc::clone(&self.0) as Arc<dyn LinkDriver>)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_uplink_start_follows_a_fail_closed_stop() {
    let s = scratch(&["https://relay.example"]);
    let paused = Arc::new(Paused::default());
    let reached = Arc::new(AtomicBool::new(false));
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *paused.entered.lock().unwrap() = Some(entered_tx);
    *paused.release.lock().unwrap() = Some(release_rx);
    let lane = PausedLane(Arc::clone(&paused), Arc::clone(&reached));
    let d = start(&s, s.options(), &[&lane]).await;
    assert_eq!(
        *paused.log.lock().unwrap(),
        vec!["stop"],
        "the gate starts closed"
    );
    // the gate opens: the reach loop starts the uplinks and the driver pauses inside start
    reached.store(true, Ordering::SeqCst);
    d.core.poke_reach();
    tokio::task::spawn_blocking(move || entered_rx.recv_timeout(WAIT).unwrap())
        .await
        .unwrap();
    // meanwhile the node fails closed: the transition waits for the start, then stops the driver
    let core = Arc::clone(&d.core);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        core.enter_fail_closed("test");
        done_tx.send(()).unwrap();
    });
    assert!(
        done_rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "the stop waits for the start"
    );
    release_tx.send(()).unwrap();
    tokio::task::spawn_blocking(move || done_rx.recv_timeout(WAIT).unwrap())
        .await
        .unwrap();
    assert_eq!(*paused.log.lock().unwrap(), vec!["stop", "start", "stop"]);
    assert_eq!(d.core.relays().uplink_state(), "fail-closed");
    d.core.poke_reach();
    assert_eq!(
        *paused.log.lock().unwrap(),
        vec!["stop", "start", "stop"],
        "no start after the stop"
    );
}

#[derive(Default)]
struct Direct(Mutex<Vec<String>>);

impl goat2_pen_node::runtime::ports::DirectDriver for Direct {
    fn start(&self, core: &Arc<Core>, request: &goat2_pen_node::runtime::direct::DirectRequest) {
        self.0.lock().unwrap().push(format!("start {request:?}"));
        core.direct()
            .set(goat2_pen_node::runtime::direct::DirectStatus {
                state: "127.0.0.1:9".into(),
                mode: "lan".into(),
                ..Default::default()
            });
    }
    fn stop(&self, _core: &Arc<Core>) {
        self.0.lock().unwrap().push("stop".into());
    }
}

struct DirectLane(Arc<Direct>);

impl Lane for DirectLane {
    fn name(&self) -> &'static str {
        "direct"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.direct(Arc::clone(&self.0) as Arc<dyn goat2_pen_node::runtime::ports::DirectDriver>)
    }
}

#[tokio::test]
async fn the_direct_driver_never_starts_after_a_stop() {
    // a node that failed closed before it runs: the stop ran, so no start follows
    let s = scratch(&[]);
    let direct = Arc::new(Direct::default());
    let mut d = goat2_pen_node::Daemon::new(s.options()).unwrap();
    d.install(&DirectLane(Arc::clone(&direct))).unwrap();
    d.core().enter_fail_closed("test");
    let core = Arc::clone(d.core());
    let task = tokio::spawn(d.run(std::future::pending()));
    until(|| s.sock().exists()).await;
    assert_eq!(
        call(&s.sock(), b"{\"op\":\"impl.yield\"}\n").await,
        b"{\"t\":\"yielding\"}\n"
    );
    tokio::time::timeout(WAIT, task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(core.fail_closed().is_some());
    assert!(
        direct
            .0
            .lock()
            .unwrap()
            .iter()
            .all(|e| !e.starts_with("start")),
        "{:?}",
        direct.0.lock().unwrap()
    );
    // a healthy node starts it once with the request and stops it on shutdown; status shows what it reported
    let s = scratch(&[]);
    let direct = Arc::new(Direct::default());
    let mut o = s.options();
    o.direct = goat2_pen_node::runtime::direct::DirectRequest::Tailnet;
    let d = start(&s, o, &[&DirectLane(Arc::clone(&direct))]).await;
    let st: serde_json::Value =
        serde_json::from_slice(&call(&s.sock(), b"{\"op\":\"status\"}\n").await).unwrap();
    assert_eq!(
        (st["direct"].as_str(), st["directMode"].as_str()),
        (Some("127.0.0.1:9"), Some("lan"))
    );
    d.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, d.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        *direct.0.lock().unwrap(),
        vec!["start Tailnet".to_owned(), "stop".to_owned()]
    );
}
