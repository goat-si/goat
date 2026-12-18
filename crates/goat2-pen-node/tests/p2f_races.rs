//! P2-F: the run's end against work already under way. A `tailscale serve` addition whose status read hangs (or
//! fails) after the route was added is finished by the stop (or by the call itself), so no route GOAT added is left
//! behind; an mDNS start that was reading the interfaces when the run ended sends nothing, and no listener opens.
//! Every pause is a gate the test opens; nothing waits on a fixed time.
#![cfg(unix)]

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use common::*;
use goat2_pen_discovery::mdns::MemoryBus;
use goat2_pen_node::StopReason;
use goat2_pen_node::discovery::rules::IfaceAddr;
use goat2_pen_node::discovery::{DiscoveryLane, DiscoveryOptions, MdnsMode, SERVE_OWNER_FILE};
use goat2_pen_node::runtime::direct::DirectRequest;
use goat2_pen_proto::wire::ChannelTag;
use serde_json::{Value, json};
use tokio::sync::Notify;

fn opts() -> DiscoveryOptions {
    let mut o = DiscoveryOptions::new(ChannelTag::Release);
    o.direct_lan = "127.0.0.1:0".into();
    o.mdns = MdnsMode::Off;
    o.windows = false;
    o.interfaces = Some(Arc::new(Vec::new));
    o.default_route = Some(Arc::new(|| None));
    o.tailnet_every = Duration::from_secs(3600);
    o.lan_check_every = Duration::from_secs(3600);
    o
}

/// What the status read after a successful `--bg` does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterAdd {
    Hang,
    Fail,
    /// The first read after the add fails, the next (the call's compensation) hangs.
    FailThenHang,
}

/// A fake Tailscale CLI over one serve config.
struct Fake {
    config: Mutex<Value>,
    added: AtomicBool,
    post_add_reads: AtomicUsize,
    entered: Notify,
    after: AfterAdd,
}

impl Fake {
    fn new(after: AfterAdd) -> Arc<Self> {
        Arc::new(Fake {
            config: Mutex::new(json!({})),
            added: AtomicBool::new(false),
            post_add_reads: AtomicUsize::new(0),
            entered: Notify::new(),
            after,
        })
    }

    async fn run(self: Arc<Self>, args: Vec<String>) -> Result<Vec<u8>, String> {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["serve", "status", "--json"] => {
                let n = if self.added.load(Ordering::SeqCst) {
                    self.post_add_reads.fetch_add(1, Ordering::SeqCst) + 1
                } else {
                    0
                };
                match (self.after, n) {
                    // dropped when the run ends; never answers
                    (AfterAdd::Hang, 1) | (AfterAdd::FailThenHang, 2) => {
                        self.entered.notify_one();
                        std::future::pending::<()>().await;
                    }
                    (AfterAdd::Fail, 1) => {
                        self.entered.notify_one();
                        return Err("exit status: 1: tailscaled is restarting".into());
                    }
                    (AfterAdd::FailThenHang, 1) => {
                        return Err("exit status: 1: tailscaled is restarting".into());
                    }
                    _ => {}
                }
                Ok(serde_json::to_vec(&*self.config.lock().unwrap()).unwrap())
            }
            ["serve", "--bg", tcp, to] => {
                let p = tcp.strip_prefix("--tcp=").unwrap().to_owned();
                self.config.lock().unwrap()["TCP"] =
                    json!({p: {"TCPForward": to.strip_prefix("tcp://").unwrap()}});
                self.added.store(true, Ordering::SeqCst);
                Ok(Vec::new())
            }
            ["serve", _, "off"] => {
                self.config.lock().unwrap()["TCP"] = json!({});
                Ok(Vec::new())
            }
            _ => Err(format!("unexpected {a:?}")),
        }
    }

    fn routes_empty(&self) -> bool {
        self.config.lock().unwrap()["TCP"]
            .as_object()
            .is_none_or(serde_json::Map::is_empty)
    }
}

fn windows_tailnet(fake: &Arc<Fake>) -> (DiscoveryOptions, u16) {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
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
    let f = Arc::clone(fake);
    o.tailscale = Some(Arc::new(move |args| Box::pin(Arc::clone(&f).run(args))));
    (o, port)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_route_added_while_the_node_fails_closed_is_removed_by_the_stop() {
    let fake = Fake::new(AfterAdd::Hang);
    let (o, port) = windows_tailnet(&fake);
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(o);
    let r = start(&s, s.options(), &[&lane]).await;
    let sock = s.sock();
    let pending = tokio::spawn(async move {
        call_verified(&sock, b"{\"op\":\"direct.set\",\"mode\":\"tailnet\"}\n").await
    });
    // the route is in place and named; the read that would install it hangs
    tokio::time::timeout(WAIT, fake.entered.notified())
        .await
        .unwrap();
    assert!(!fake.routes_empty());
    assert!(s.path(SERVE_OWNER_FILE).exists());
    r.core
        .enter_fail_closed("test: fail closed during a route addition");
    // the stop took the addition over: the route GOAT added and its record go, with no daemon stop and no answer
    until(|| fake.routes_empty() && !s.path(SERVE_OWNER_FILE).exists()).await;
    let answer: Value =
        serde_json::from_slice(&tokio::time::timeout(WAIT, pending).await.unwrap().unwrap())
            .unwrap();
    assert_ne!(
        answer["direct"],
        json!(format!("100.101.102.103:{port}")),
        "{answer}"
    );
    assert_eq!(r.core.direct().get().state, "off");
    r.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(fake.routes_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_compensation_that_hangs_when_the_node_fails_closed_is_finished_by_the_stop() {
    let fake = Fake::new(AfterAdd::FailThenHang);
    let (o, _port) = windows_tailnet(&fake);
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(o);
    let r = start(&s, s.options(), &[&lane]).await;
    let sock = s.sock();
    let pending = tokio::spawn(async move {
        call_verified(&sock, b"{\"op\":\"direct.set\",\"mode\":\"tailnet\"}\n").await
    });
    // the read after the add failed; the call's own removal is waiting on Tailscale
    tokio::time::timeout(WAIT, fake.entered.notified())
        .await
        .unwrap();
    assert!(!fake.routes_empty());
    r.core
        .enter_fail_closed("test: fail closed during the compensation");
    // the call still owned the addition, so the stop finishes it: the route and its record go
    until(|| fake.routes_empty() && !s.path(SERVE_OWNER_FILE).exists()).await;
    tokio::time::timeout(WAIT, pending).await.unwrap().unwrap();
    r.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(fake.routes_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_read_after_the_add_removes_the_route_again() {
    let fake = Fake::new(AfterAdd::Fail);
    let (o, _port) = windows_tailnet(&fake);
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(o);
    let r = start(&s, s.options(), &[&lane]).await;
    let answer: Value = serde_json::from_slice(
        &call_verified(&s.sock(), b"{\"op\":\"direct.set\",\"mode\":\"tailnet\"}\n").await,
    )
    .unwrap();
    assert_eq!(answer["direct"], "failed", "{answer}");
    assert_eq!(
        answer["directError"],
        "tailscale serve is not available (exit status: 1: tailscaled is restarting); this machine uses its relays"
    );
    // compensated in the call itself: nothing GOAT added stays, and the record is gone
    assert!(fake.routes_empty());
    assert!(!s.path(SERVE_OWNER_FILE).exists());
    r.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

/// A gate the interface seam waits on, at its `n`th call.
struct Pause {
    calls: AtomicUsize,
    at: usize,
    open: Mutex<bool>,
    cv: Condvar,
    reached: AtomicBool,
}

impl Pause {
    fn interfaces(&self) -> Vec<IfaceAddr> {
        if self.calls.fetch_add(1, Ordering::SeqCst) + 1 == self.at {
            self.reached.store(true, Ordering::SeqCst);
            let mut open = self.open.lock().unwrap();
            while !*open {
                open = self.cv.wait(open).unwrap();
            }
        }
        vec![IfaceAddr::new("en0", 1500, "192.168.60.2".parse().unwrap())]
    }

    fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.cv.notify_all();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_mdns_start_that_reads_the_interfaces_when_the_run_ends_sends_nothing() {
    let bus = MemoryBus::new();
    let observer = bus.join("observer");
    // the startup reads the interfaces once for lan mode's Tailscale set, then once for the mDNS record: pause there
    let pause = Arc::new(Pause {
        calls: AtomicUsize::new(0),
        at: 2,
        open: Mutex::new(false),
        cv: Condvar::new(),
        reached: AtomicBool::new(false),
    });
    let listens = Arc::new(AtomicUsize::new(0));
    let mut o = opts();
    o.mdns = MdnsMode::Memory(Arc::clone(&bus));
    let p = Arc::clone(&pause);
    o.interfaces = Some(Arc::new(move || p.interfaces()));
    let l = Arc::clone(&listens);
    o.listen = Some(Arc::new(move |_addr: &str| {
        l.fetch_add(1, Ordering::SeqCst);
        let ln = std::net::TcpListener::bind("127.0.0.1:0")?;
        let a = ln.local_addr()?;
        Ok((ln, a))
    }));
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(o);
    let mut so = s.options();
    so.direct = DirectRequest::Listen {
        addr: "127.0.0.1:0".into(),
        private_peers_only: false,
    };
    let r = start(&s, so, &[&lane]).await;
    until(|| pause.reached.load(Ordering::SeqCst)).await;
    // the run ends while the mDNS record is being built, then the interfaces answer
    r.core
        .enter_fail_closed("test: fail closed during the mDNS start");
    pause.release();
    r.core.stop(StopReason::Signal);
    // the run returns after the lane's drain, which waits for the startup that was paused
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        observer.try_recv().is_none(),
        "an mDNS packet went out after the run ended"
    );
    assert_eq!(
        listens.load(Ordering::SeqCst),
        1,
        "only the startup listener opened"
    );
    assert!(lane.direct().direct_addr().is_none());
}

/// A Tailscale CLI whose serve config already holds GOAT's forward; the first status read waits on a gate.
struct Preseeded {
    config: Mutex<Value>,
    reads: AtomicUsize,
    offs: AtomicUsize,
    bgs: AtomicUsize,
    entered: Notify,
}

impl Preseeded {
    async fn run(self: Arc<Self>, args: Vec<String>) -> Result<Vec<u8>, String> {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["serve", "status", "--json"] => {
                if self.reads.fetch_add(1, Ordering::SeqCst) == 0 {
                    self.entered.notify_one();
                    // dropped when the run ends; never answers
                    std::future::pending::<()>().await;
                }
                Ok(serde_json::to_vec(&*self.config.lock().unwrap()).unwrap())
            }
            ["serve", "--bg", ..] => {
                self.bgs.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            }
            ["serve", _, "off"] => {
                self.offs.fetch_add(1, Ordering::SeqCst);
                self.config.lock().unwrap()["TCP"] = json!({});
                Ok(Vec::new())
            }
            _ => Err(format!("unexpected {a:?}")),
        }
    }
}

/// A tailnet start on Windows that would reuse GOAT's forward already in place; the node fails closed while the
/// first status read is under way. Returns the number of `off` calls and whether the forward is still there.
async fn reused_forward_at_fail_closed(named: bool) -> (usize, usize, bool) {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let target = format!("127.0.0.1:{port}");
    let fake = Arc::new(Preseeded {
        config: Mutex::new(json!({"TCP": {port.to_string(): {"TCPForward": target}}})),
        reads: AtomicUsize::new(0),
        offs: AtomicUsize::new(0),
        bgs: AtomicUsize::new(0),
        entered: Notify::new(),
    });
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
    let f = Arc::clone(&fake);
    o.tailscale = Some(Arc::new(move |args| Box::pin(Arc::clone(&f).run(args))));
    let s = scratch(&[]);
    if named {
        // an earlier run of this node added it and named it
        std::fs::write(
            s.path(SERVE_OWNER_FILE),
            format!("{{\"routes\":[{{\"port\":{port},\"target\":\"{target}\"}}]}}\n"),
        )
        .unwrap();
    }
    let lane = DiscoveryLane::new(o);
    let mut so = s.options();
    so.direct = DirectRequest::Tailnet;
    let r = start(&s, so, &[&lane]).await;
    tokio::time::timeout(WAIT, fake.entered.notified())
        .await
        .unwrap();
    r.core
        .enter_fail_closed("test: fail closed before the reused route is installed");
    r.core.stop(StopReason::Signal);
    // the run returns after the lane's drain, which runs the stop's sweep
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!s.path(SERVE_OWNER_FILE).exists(), "nothing stays named");
    let left = !fake.config.lock().unwrap()["TCP"]
        .as_object()
        .unwrap()
        .is_empty();
    (
        fake.offs.load(Ordering::SeqCst),
        fake.bgs.load(Ordering::SeqCst),
        left,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forward_this_node_named_goes_once_when_the_run_ends_before_it_is_reused() {
    assert_eq!(reused_forward_at_fail_closed(true).await, (1, 0, false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forward_this_node_did_not_name_is_left_alone() {
    assert_eq!(reused_forward_at_fail_closed(false).await, (0, 0, true));
}

/// A Tailscale CLI whose first `off` waits on a gate; once applied, someone else puts the same forward back.
struct SlowOff {
    config: Mutex<Value>,
    offs: AtomicUsize,
    entered: Notify,
    gate: Notify,
}

impl SlowOff {
    async fn run(self: Arc<Self>, args: Vec<String>) -> Result<Vec<u8>, String> {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        match a.as_slice() {
            ["serve", "status", "--json"] => {
                Ok(serde_json::to_vec(&*self.config.lock().unwrap()).unwrap())
            }
            ["serve", "--bg", tcp, to] => {
                let p = tcp.strip_prefix("--tcp=").unwrap().to_owned();
                self.config.lock().unwrap()["TCP"] =
                    json!({p: {"TCPForward": to.strip_prefix("tcp://").unwrap()}});
                Ok(Vec::new())
            }
            ["serve", tcp, "off"] => {
                if self.offs.fetch_add(1, Ordering::SeqCst) == 0 {
                    self.entered.notify_one();
                    self.gate.notified().await;
                    // applied; then another program adds the same forward on that port (not this node's)
                    let p = tcp.strip_prefix("--tcp=").unwrap().to_owned();
                    let mut c = self.config.lock().unwrap();
                    let fwd = c["TCP"][&p].clone();
                    c["TCP"] = json!({p: fwd});
                    return Ok(Vec::new());
                }
                self.config.lock().unwrap()["TCP"] = json!({});
                Ok(Vec::new())
            }
            _ => Err(format!("unexpected {a:?}")),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_stop_waits_for_a_removal_under_way_and_sends_no_second_off() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let fake = Arc::new(SlowOff {
        config: Mutex::new(json!({})),
        offs: AtomicUsize::new(0),
        entered: Notify::new(),
        gate: Notify::new(),
    });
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
    let f = Arc::clone(&fake);
    o.tailscale = Some(Arc::new(move |args| Box::pin(Arc::clone(&f).run(args))));
    let s = scratch(&[]);
    let lane = DiscoveryLane::new(o);
    let r = start(&s, s.options(), &[&lane]).await;
    let on: Value = serde_json::from_slice(
        &call_verified(&s.sock(), b"{\"op\":\"direct.set\",\"mode\":\"tailnet\"}\n").await,
    )
    .unwrap();
    assert_eq!(on["direct"], json!(format!("100.101.102.103:{port}")));
    let sock = s.sock();
    let off = tokio::spawn(async move {
        call_verified(&sock, b"{\"op\":\"direct.set\",\"mode\":\"off\"}\n").await
    });
    // the op's removal is under way (its route still named), and the node fails closed
    tokio::time::timeout(WAIT, fake.entered.notified())
        .await
        .unwrap();
    r.core
        .enter_fail_closed("test: fail closed during a route removal");
    fake.gate.notify_one();
    tokio::time::timeout(WAIT, off).await.unwrap().unwrap();
    r.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(fake.offs.load(Ordering::SeqCst), 1, "one off for one route");
    assert!(!s.path(SERVE_OWNER_FILE).exists());
    // the forward another program put back afterwards is left alone
    assert_eq!(
        fake.config.lock().unwrap()["TCP"][port.to_string()],
        json!({"TCPForward": format!("127.0.0.1:{port}")})
    );
}
