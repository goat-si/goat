//! P2-2b runtime wiring: a daemon that honours account state (`Options::honour_accounts`, D7a lifted) runs only with an
//! account gate installed, starts on a home holding account state and commits account binding and lock records; the
//! account gate decides the uplink start in Go's order (`daemon.go:824-852`: the gate, then the deletion hold, with
//! Go's `if d.halted == ""` for the anonymous hold) and honours a pending sign-out instead of failing closed
//! (`signout.go:12-46`); the relay-reached latch clears (`account.go:1001-1002`).
#![cfg(unix)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use futures_util::future::BoxFuture;
use goat2_pen_node::runtime::ports::{AccountGate, LinkDriver, RelayPlan, RelayStartDecision};
use goat2_pen_node::runtime::relays::halt;
use goat2_pen_node::{Core, Daemon, Install, Lane, StopReason};
use goat2_pen_proto::mesh::record::{RecordFields, TYPE_LOCK};
use goat2_pen_store::account_state::{ACCOUNT_STATE_FILE, PRESENCE_FILES};

/// A gate whose decision the test sets, counting reconciles and sign-out checks.
#[derive(Default)]
struct Gate {
    decision: Mutex<Option<RelayStartDecision>>,
    reconciles: AtomicUsize,
    sign_outs: AtomicUsize,
}

impl Gate {
    fn set(&self, d: RelayStartDecision) {
        *self.decision.lock().unwrap() = Some(d);
    }
}

impl AccountGate for Gate {
    fn relay_start(&self, _core: &Core) -> RelayStartDecision {
        self.decision
            .lock()
            .unwrap()
            .unwrap_or(RelayStartDecision::Anonymous)
    }
    fn reconcile_uplinks(&self) {
        self.reconciles.fetch_add(1, Ordering::SeqCst);
    }
    fn honour_sign_out(&self) -> BoxFuture<'static, ()> {
        self.sign_outs.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }
}

/// A link driver that records its starts and stops.
#[derive(Default)]
struct Links {
    events: Mutex<Vec<String>>,
}

impl LinkDriver for Links {
    fn start(&self, _core: &Arc<Core>, plan: &RelayPlan) {
        self.events
            .lock()
            .unwrap()
            .push(format!("start {}", plan.configured.len()));
    }
    fn stop(&self, _core: &Arc<Core>, why: &str) {
        self.events.lock().unwrap().push(format!("stop {why}"));
    }
}

struct Attach {
    gate: Option<Arc<Gate>>,
    links: Arc<Links>,
}

impl Lane for Attach {
    fn name(&self) -> &'static str {
        "attach"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.links(Arc::clone(&self.links) as Arc<dyn LinkDriver>)?;
        if let Some(g) = &self.gate {
            at.accounts(Arc::clone(g) as Arc<dyn AccountGate>)?;
        }
        Ok(())
    }
}

#[tokio::test]
async fn a_daemon_that_honours_accounts_runs_only_with_the_account_gate() {
    let s = scratch(&[]);
    let mut o = s.options();
    o.honour_accounts = true;
    let d = Daemon::new(o).unwrap();
    let e = d.run(std::future::pending()).await.unwrap_err().to_string();
    assert_eq!(
        e,
        "this daemon honours account state only with the account lane installed"
    );
    assert!(!s.sock().exists(), "no control socket");
}

#[tokio::test]
async fn honouring_accounts_lifts_the_start_refusal_and_the_commit_check() {
    let mut cases: Vec<(&str, &[u8])> = PRESENCE_FILES
        .iter()
        .map(|f| (*f, b"x".as_slice()))
        .collect();
    cases.push((ACCOUNT_STATE_FILE, b"{\"accountId\":\"acct-1\"}"));
    for (file, body) in cases {
        let s = scratch(&[]);
        std::fs::write(s.path(file), body).unwrap();
        let gate = Arc::new(Gate::default());
        let lane = Attach {
            gate: Some(Arc::clone(&gate)),
            links: Arc::default(),
        };
        let mut o = s.options();
        o.honour_accounts = true;
        let d = start(&s, o, &[&lane]).await;
        assert!(d.core.fail_closed().is_none(), "{file}");
        assert_eq!(
            call_verified(&s.sock(), b"{\"op\":\"stop\"}\n").await,
            b"{\"ok\":true}\n"
        );
        assert_eq!(
            tokio::time::timeout(WAIT, d.task).await.unwrap().unwrap(),
            Ok(StopReason::Stopped),
            "{file}"
        );
    }
    // a lock-on record is committed, saved and published (D7a refused it and failed the node closed)
    let s = scratch(&[]);
    let lane = Attach {
        gate: Some(Arc::default()),
        links: Arc::default(),
    };
    let mut o = s.options();
    o.honour_accounts = true;
    let d = start(&s, o, &[&lane]).await;
    let id = &s.id;
    let committed = d
        .core
        .commit_mesh(|m: &mut goat2_pen_store::mesh_file::MeshFile| {
            let f = RecordFields {
                on: true,
                ..RecordFields::default()
            };
            m.set
                .append(id, TYPE_LOCK, 1_700_000_000_002, &f)
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
    assert!(committed.unwrap().save_error.is_none());
    assert!(d.core.view().explicit_lock);
    assert!(d.core.fail_closed().is_none());
    let saved = goat2_pen_store::mesh_file::MeshFile::load(&s.home)
        .unwrap()
        .unwrap();
    assert!(
        saved.set.compute_view().explicit_lock,
        "mesh.json holds the lock"
    );
    // and the home that now holds a lock starts again
    d.core.stop(StopReason::Stopped);
    tokio::time::timeout(WAIT, d.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let mut o = s.options();
    o.honour_accounts = true;
    let again = Attach {
        gate: Some(Arc::default()),
        links: Arc::default(),
    };
    let d = start(&s, o, &[&again]).await;
    assert!(d.core.view().explicit_lock);
    d.core.stop(StopReason::Stopped);
    tokio::time::timeout(WAIT, d.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn the_account_gate_decides_the_uplink_start_in_gos_order() {
    let s = scratch(&["https://relay.example"]);
    let gate = Arc::new(Gate::default());
    gate.set(RelayStartDecision::Open);
    let links = Arc::new(Links::default());
    let lane = Attach {
        gate: Some(Arc::clone(&gate)),
        links: Arc::clone(&links),
    };
    let mut o = s.options();
    o.honour_accounts = true;
    // strict mode: without the gate the signed-out policy refuses every uplink; the gate's answer wins
    o.strict_relay_entitlement = true;
    o.reach_every = Duration::from_millis(20);
    let d = start(&s, o, &[&lane]).await;
    assert_eq!(d.core.relays().halted(), "");
    assert_eq!(*links.events.lock().unwrap(), ["start 1"]);
    // a deletion's hold: no slots, halted as account-deleted
    gate.set(RelayStartDecision::AccountDeleted);
    d.core.start_uplinks();
    assert_eq!(d.core.relays().halted(), halt::ACCOUNT_DELETED);
    assert_eq!(
        links.events.lock().unwrap().last().unwrap(),
        "stop account-deleted"
    );
    // the gate closing keeps the halt already set (Go: if d.halted == "")
    gate.set(RelayStartDecision::Anonymous);
    d.core.start_uplinks();
    assert_eq!(d.core.relays().halted(), halt::ACCOUNT_DELETED);
    // reopened, then closed from open: held as anonymous
    gate.set(RelayStartDecision::Open);
    d.core.start_uplinks();
    assert_eq!(d.core.relays().halted(), "");
    gate.set(RelayStartDecision::Anonymous);
    d.core.start_uplinks();
    assert_eq!(d.core.relays().halted(), halt::ANONYMOUS);
    // the reach loop reconciles through the gate
    let before = gate.reconciles.load(Ordering::SeqCst);
    until(|| gate.reconciles.load(Ordering::SeqCst) > before).await;
    d.core.stop(StopReason::Stopped);
    tokio::time::timeout(WAIT, d.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn a_pending_sign_out_is_the_account_gates_to_honour() {
    let s = scratch(&[]);
    let gate = Arc::new(Gate::default());
    let lane = Attach {
        gate: Some(Arc::clone(&gate)),
        links: Arc::default(),
    };
    std::fs::write(s.path("signout.pending"), b"1\n").unwrap();
    let mut o = s.options();
    o.honour_accounts = true;
    o.signout_every = Duration::from_millis(20);
    let d = start(&s, o, &[&lane]).await;
    // checked before the first uplink (before ready), then every period
    assert!(gate.sign_outs.load(Ordering::SeqCst) >= 1);
    until(|| gate.sign_outs.load(Ordering::SeqCst) >= 3).await;
    assert!(
        d.core.fail_closed().is_none(),
        "the node did not fail closed"
    );
    d.core.stop(StopReason::Stopped);
    tokio::time::timeout(WAIT, d.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[test]
fn the_relay_reached_latch_clears() {
    let b = goat2_pen_node::runtime::relays::RelayBoard::default();
    let g = b
        .open(vec![goat2_pen_node::runtime::relays::Slot {
            url: "https://relay.example".into(),
            uplink: "connecting".into(),
            ..Default::default()
        }])
        .unwrap();
    assert!(b.set_uplink("https://relay.example", g, "up"));
    assert!(b.reached_up() && b.last_up().is_some());
    b.clear_reached();
    assert!(!b.reached_up() && b.last_up().is_none());
}
