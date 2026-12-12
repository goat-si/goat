//! #5517: a machine that just joined the fleet read `link.phase: "idle"`, `cached: true` ("last known", greyed out and
//! not pickable in Run on) until someone called machine.connect, although Pen saw it online and its host answered.

use super::*;

fn working_status(device: &str) -> PeerHostStatus {
    let mut status = sample_peer_status(device, "2026-12-12T10:00:00Z");
    status.work = Some(
        serde_json::from_value(serde_json::json!({"running": 0, "attention": 0, "agents": []}))
            .unwrap(),
    );
    status
}

fn row(pen: &PenLinks, device: &str) -> FleetMachine {
    pen.fleet_machines()
        .into_iter()
        .find(|m| m.status.machine.node_id == device)
        .expect("machine row")
}

fn scripted(device: &str) -> Arc<ScriptedStatusTransport> {
    Arc::new(ScriptedStatusTransport {
        device: device.into(),
        calls: Mutex::new(std::collections::VecDeque::new()),
        fallback_outcome: Some(working_status(device)),
    })
}

/// Waits (bounded) for `done`, re-checking at every fleet state change.
async fn changes_until(pen: &PenLinks, what: &str, done: impl Fn() -> bool) {
    let mut changes = pen.state_tx.subscribe();
    let waited = tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            changes.changed().await.expect("links alive");
        }
    })
    .await;
    assert!(waited.is_ok(), "{what}");
}

/// Lets every task that is ready run, with no timer: in-memory dials, hellos and status reads finish within it.
async fn settle() {
    for _ in 0..2_000 {
        tokio::task::yield_now().await;
    }
}

/// A machine Pen sees online whose host answered its status a moment ago is live without a card link: the row is
/// not a last-known record. Without that status it stays as it was, and once it is old it is last known again.
#[tokio::test]
async fn a_reachable_machine_without_a_link_is_live_not_last_known() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = PenLinks::with_transport(
        scripted("device-a"),
        "self".into(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.set_unlinked_probe_interval(Duration::from_secs(3600));
    pen.sync(&[member(A)]);
    pen.mux_pool
        .lock()
        .unwrap()
        .legacy_no_mux
        .insert(A.to_owned());

    pen.probe_unlinked_host_status(A, "device-a").await;

    let a = row(&pen, "device-a");
    assert!(a.work.is_some(), "the probe's status is on the row: {a:?}");
    assert_eq!(a.status.state, MachineState::Online);
    assert!(!pen.links.has_link("device-a"), "no card link was opened");
    assert_eq!(a.cached, None, "live, not last known: {a:?}");

    // The same numbers, but older than LIVE_STATUS_FOR: last known.
    {
        let mut held = pen.members.lock().unwrap();
        held.get_mut(A).unwrap().last_status_at =
            std::time::Instant::now().checked_sub(LIVE_STATUS_FOR + Duration::from_secs(1));
    }
    assert_eq!(row(&pen, "device-a").cached, Some(true));
    // A machine Pen no longer sees keeps its numbers as last known, however fresh.
    {
        let mut held = pen.members.lock().unwrap();
        let m = held.get_mut(A).unwrap();
        m.last_status_at = Some(std::time::Instant::now());
        m.info.online = false;
    }
    let a = row(&pen, "device-a");
    assert_eq!(a.status.state, MachineState::Offline);
    assert_eq!(a.cached, Some(true));
    pen.stop();
}

/// A member bound just now gets its status read at once while someone looks at this host (the next periodic probe
/// is an hour away here), and becomes a live row without machine.connect or a card link.
#[tokio::test]
async fn a_newly_joined_machine_is_read_at_once_while_someone_looks() {
    let bindings = Arc::new(Bindings::in_memory());
    let pen = PenLinks::with_transport(
        scripted("device-a"),
        "self".into(),
        RemoteLinks::new(),
        bindings.clone(),
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.set_unlinked_probe_interval(Duration::from_secs(3600));
    let _observer = pen.acquire_observer();
    pen.mux_pool
        .lock()
        .unwrap()
        .legacy_no_mux
        .insert(A.to_owned());
    // The observer's first sweep (no members yet) passes before the member exists.
    settle().await;
    assert_eq!(pen.probe_sweeps.load(Ordering::Relaxed), 1);

    pen.sync(&[member(A)]);

    changes_until(&pen, "the new member's status was read", || {
        pen.cached_status(A).is_some()
    })
    .await;
    assert_eq!(bindings.device_of(A).as_deref(), Some("device-a"));
    assert_eq!(
        pen.probe_sweeps.load(Ordering::Relaxed),
        1,
        "read by the new member's probe, not a periodic sweep"
    );
    let a = row(&pen, "device-a");
    assert_eq!(a.status.state, MachineState::Online);
    assert_eq!(a.cached, None, "{a:?}");
    assert!(!pen.links.has_link("device-a"));
    pen.stop();
}

/// With nobody looking (a headless host, Client-Gated Star) a new member is bound but not read: no extra status
/// traffic to every machine that joins a fleet of workers.
#[tokio::test]
async fn a_newly_joined_machine_is_not_read_when_nobody_looks() {
    let bindings = Arc::new(Bindings::in_memory());
    let pen = PenLinks::with_transport(
        scripted("device-a"),
        "self".into(),
        RemoteLinks::new(),
        bindings.clone(),
        Arc::new(IdentityAlerts::default()),
        None,
    );
    pen.set_unlinked_probe_interval(Duration::from_secs(3600));
    pen.sync(&[member(A)]);
    changes_until(&pen, "bound", || bindings.device_of(A).is_some()).await;
    settle().await;
    assert!(pen.cached_status(A).is_none());
    assert!(pen.pending_rechecks.lock().unwrap().is_empty());
    pen.stop();
}
