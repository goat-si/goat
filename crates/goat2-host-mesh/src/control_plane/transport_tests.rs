//! The control transport against peers that do not answer: what makes it dial again at once, and
//! what a changed route does to a dial in progress. Paused time.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_control::state::LineageId;
use goat2_control::{
    ControlTimings, ControlTransport as _, NodeId, PeerRoles, RaftRequest, RaftResponse,
    TransportError,
};
use goat2_mesh::pen::SnapshotMember;
use tokio::io::{AsyncReadExt as _, DuplexStream};
use tokio::sync::oneshot;

use super::test_cluster::{InProcClusterRouter, InProcDialer};
use super::transport::{ClusterTransport, SnapshotChange};
use crate::control_plane::{
    BoxedRaftStream, ControlPlaneConfig, ControlPlaneHandle, PeerDirectory, PeerEndpoint,
    RaftDialFuture, RaftDialer, SwappableRaftDialer,
};
use crate::pen_links::Bindings;

const PEN: [&str; 2] = ["aaaaaaaaaaaaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbbbbbbbbbbbb"];

/// Hands every dial to the test.
#[derive(Clone, Default)]
struct Script(Arc<Mutex<VecDeque<oneshot::Sender<io::Result<BoxedRaftStream>>>>>);

impl RaftDialer for Script {
    fn dial(&self, _: NodeId, _: &str) -> RaftDialFuture {
        let (answer, dialled) = oneshot::channel();
        self.0.lock().unwrap().push_back(answer);
        Box::pin(async move { dialled.await.map_err(io::Error::other)? })
    }
}

impl Script {
    fn next(&self) -> oneshot::Sender<io::Result<BoxedRaftStream>> {
        self.0.lock().unwrap().pop_front().expect("a dial")
    }

    fn is_idle(&self) -> bool {
        self.0.lock().unwrap().is_empty()
    }
}

/// An append from node 1 to node 2.
fn append(lineage: &LineageId) -> RaftRequest {
    serde_json::from_value(serde_json::json!({
        "lineage": lineage,
        "rpc": { "type": "append", "body": {
            "vote": { "leader_id": { "term": 1, "node_id": 1 }, "committed": true },
            "prev_log_id": null, "entries": [], "leader_commit": null,
        }}
    }))
    .expect("valid append")
}

async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

type Call = tokio::task::JoinHandle<Result<RaftResponse, TransportError>>;

async fn send(transport: &Arc<ClusterTransport>, lineage: &LineageId) -> Call {
    let (transport, request) = (transport.clone(), append(lineage));
    let call = tokio::spawn(async move { transport.call(2, "B", request).await });
    settle().await;
    call
}

fn transport(routes: &SwappableRaftDialer, lineage: Option<LineageId>) -> Arc<ClusterTransport> {
    let identity = lineage.map(|lineage| (1, lineage));
    let transport = ClusterTransport::new(routes.clone(), identity, ControlTimings::relay());
    transport.set_peers(&PeerRoles {
        voters: [1].into(),
        learners: [2].into(),
    });
    Arc::new(transport)
}

#[tokio::test(start_paused = true)]
async fn a_route_change_ends_the_dial_in_progress_and_any_wait() {
    let auto = LineageId {
        n: 1,
        id: uuid::Uuid::new_v4().to_string(),
    };
    for lineage in [None, Some(auto)] {
        let script = Script::default();
        let routes = SwappableRaftDialer::with_dialer(Arc::new(script.clone()));
        let transport = transport(&routes, lineage.clone());
        let lineage = lineage.unwrap_or_else(LineageId::first);
        let refuse = || io::Result::Err(io::ErrorKind::ConnectionRefused.into());

        // Hanging while Pen connects.
        let call = send(&transport, &lineage).await;
        let hung = script.next();
        routes.invalidate();
        settle().await;
        assert!(hung.is_closed(), "the dial over the old route goes on");
        assert!(call.is_finished() || !script.is_idle());
        if !call.is_finished() {
            script.next().send(refuse()).ok().unwrap();
        }
        assert!(call.await.unwrap().is_err());

        // Hanging while both ends agree on the record, on an automatic one.
        let call = send(&transport, &lineage).await;
        let (near, mut far): (DuplexStream, _) = tokio::io::duplex(1 << 16);
        script.next().send(Ok(Box::pin(near))).ok().unwrap();
        settle().await;
        if lineage.is_auto() {
            assert!(!call.is_finished());
            routes.invalidate();
            settle().await;
            let mut preface = Vec::new();
            far.read_to_end(&mut preface).await.unwrap();
            assert_eq!(preface.len(), 48, "closed after our preface");
        } else {
            drop(far);
        }
        settle().await;
        while let Some(dial) = { script.0.lock().unwrap().pop_front() } {
            let _ = dial.send(refuse());
            settle().await;
        }
        assert!(call.await.unwrap().is_err());

        // Six failures earn a wait, and a new route ends it.
        for _ in 0..6 {
            tokio::time::advance(Duration::from_secs(16)).await;
            let call = send(&transport, &lineage).await;
            script.next().send(refuse()).ok().unwrap();
            assert!(call.await.unwrap().is_err());
        }
        assert!(send(&transport, &lineage).await.await.unwrap().is_err());
        assert!(script.is_idle(), "waiting");
        routes.invalidate();
        let call = send(&transport, &lineage).await;
        script.next().send(refuse()).ok().unwrap();
        assert!(call.await.unwrap().is_err());
    }
}

#[tokio::test(start_paused = true)]
async fn calls_this_machine_cannot_make_earn_no_wait() {
    let routes = SwappableRaftDialer::new();
    let transport = transport(&routes, None);
    for _ in 0..10 {
        let failed = send(&transport, &LineageId::first()).await.await.unwrap();
        let expected = TransportError::Unreachable("raft transport not attached".into());
        assert_eq!(failed.unwrap_err(), expected);
    }
}

fn member(pen: &str, online: bool) -> SnapshotMember {
    SnapshotMember {
        node_id: pen.into(),
        noise_pub: "fixture".into(),
        name: "B".into(),
        online,
    }
}

#[test]
fn a_member_coming_online_is_told_apart_from_a_changed_route() {
    let (peers, bindings) = (PeerDirectory::new(), Bindings::in_memory());
    let sync = |online| peers.sync_snapshot_members(&[member(PEN[1], online)], &bindings);
    let change = |routes, came_online: &[&str]| SnapshotChange {
        routes,
        came_online: came_online.iter().map(|id| (*id).to_owned()).collect(),
    };
    assert_eq!(sync(false), change(true, &[]));
    assert_eq!(sync(true), change(false, &[PEN[1]]));
    assert_eq!(sync(true), change(false, &[]));
    assert_eq!(sync(false), change(false, &[]));
    peers.clear_snapshot_members();
    assert_eq!(sync(true), change(true, &[PEN[1]]));
}

/// The in-process network, counting dials.
struct Counted {
    dialer: InProcDialer,
    dials: Arc<AtomicUsize>,
}

impl RaftDialer for Counted {
    fn dial(&self, target: NodeId, addr: &str) -> RaftDialFuture {
        self.dials.fetch_add(1, Ordering::SeqCst);
        self.dialer.dial(target, addr)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Signal {
    Nothing,
    PenOnline,
    InboundStream,
}

/// How long a learner off for ten minutes stays behind when it returns right after a failed dial.
async fn learner_returns(signal: Signal) -> Duration {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let (router, dials) = (Arc::new(InProcClusterRouter::default()), Arc::default());
    let mut cps = Vec::new();
    for (i, dir) in dirs.iter().enumerate() {
        let (id, machine) = (i as u64 + 1, format!("m{}", i + 1));
        let path = dir.path().to_path_buf();
        let mut config =
            ControlPlaneConfig::cluster_member(path, machine, id, "cluster-returns", i == 0);
        config.timings = ControlTimings::relay();
        let dialer = InProcDialer {
            caller_pen_node_id: PEN[i].into(),
            router: router.clone(),
        };
        let dials = if i == 0 {
            Arc::clone(&dials)
        } else {
            Arc::default()
        };
        let dialer = Arc::new(Counted { dialer, dials });
        cps.push(
            ControlPlaneHandle::start_with_dialer(config, dialer)
                .await
                .unwrap(),
        );
    }
    let bindings = Bindings::in_memory();
    for (cp, other) in [(&cps[0], 1), (&cps[1], 0)] {
        cp.peers().upsert_peer(PeerEndpoint {
            node_id: other as u64 + 1,
            machine_id: format!("m{}", other + 1),
            pen_node_id: PEN[other].into(),
            noise_pub: Some("fixture".into()),
        });
    }
    let lead = cps[0].clone();
    lead.wait_for_leader(Duration::from_secs(60)).await.unwrap();
    lead.sync_pen_snapshot(&[member(PEN[1], false)], &bindings);
    let joining = lead.clone();
    let mut joined = tokio::spawn(async move { joining.add_learner(2, "m2").await });
    let ten_minutes = tokio::time::timeout(Duration::from_secs(600), &mut joined).await;
    assert!(ten_minutes.is_err(), "the learner is off");
    let seen = dials.load(Ordering::SeqCst);
    assert!(seen < 60, "{seen} dials in ten minutes");
    let poll = Duration::from_millis(20);
    while dials.load(Ordering::SeqCst) == seen {
        // discipline-allow: test-fixed-sleep paused clock, no real time passes
        tokio::time::sleep(poll).await;
    }
    settle().await;

    router.register(2, cps[1].clone());
    let (near, far) = tokio::io::duplex(1 << 16);
    match signal {
        Signal::Nothing => {}
        Signal::PenOnline => lead.sync_pen_snapshot(&[member(PEN[1], true)], &bindings),
        Signal::InboundStream => {
            let lead = lead.clone();
            tokio::spawn(async move {
                let open = std::future::pending();
                lead.serve_verified_stream(PEN[1].into(), far, open).await;
            });
        }
    }
    let back = tokio::time::Instant::now();
    joined.await.unwrap().expect("caught up");
    let took = back.elapsed();
    drop(near);
    for cp in cps {
        cp.shutdown().await;
    }
    took
}

#[tokio::test(start_paused = true)]
async fn a_returning_learner_is_dialled_at_once_when_pen_or_the_learner_says_so() {
    let unannounced = learner_returns(Signal::Nothing).await;
    assert!(unannounced > Duration::from_secs(8), "{unannounced:?}");
    assert!(unannounced < Duration::from_secs(20), "{unannounced:?}");
    for signal in [Signal::PenOnline, Signal::InboundStream] {
        let took = learner_returns(signal).await;
        println!("RETURNED {signal:?}: {took:?}, unannounced {unannounced:?}");
        assert!(took < Duration::from_secs(1), "{signal:?}: {took:?}");
    }
}

/// Answers the preface of an automatic record as node 2, then accepts every append.
async fn answer_as_voter(mut stream: DuplexStream, lineage: LineageId) {
    let bound = super::transport::bind_auto(&mut stream, &lineage, 2, 1, false).await;
    bound.expect("both ends name the same record");
    let accept = |_: RaftRequest| async {
        serde_json::from_value(serde_json::json!({
            "type": "reply",
            "body": { "type": "append", "body": { "Ok": { "accepted": null } } }
        }))
        .expect("valid reply")
    };
    goat2_control::wire::serve_line(stream, accept).await;
}

/// A voter of an automatic record goes off for two minutes, on the transport the host runs, with
/// the policy that allows or forbids each peer in place.
#[tokio::test(start_paused = true)]
async fn an_automatic_voter_that_is_off_is_paced_and_policy_still_decides() {
    let lineage = LineageId {
        n: 1,
        id: uuid::Uuid::new_v4().to_string(),
    };
    let script = Script::default();
    let routes = SwappableRaftDialer::with_dialer(Arc::new(script.clone()));
    let allowed =
        tokio::sync::watch::Sender::new(std::collections::BTreeSet::from(["B".to_owned()]));
    let check = allowed.clone();
    let _ = routes.policy.set(Box::new(move |machine| {
        let peers = check.subscribe();
        let allows = peers.borrow().contains(machine);
        allows.then_some(peers)
    }));
    let identity = Some((1, lineage.clone()));
    let transport = ClusterTransport::new(routes, identity, ControlTimings::relay());
    transport.set_peers(&PeerRoles {
        voters: [1, 2, 3].into(),
        learners: [].into(),
    });
    let transport = Arc::new(transport);
    let connect = async || {
        let call = send(&transport, &lineage).await;
        let (near, far) = tokio::io::duplex(1 << 16);
        script.next().send(Ok(Box::pin(near))).ok().unwrap();
        let server = tokio::spawn(answer_as_voter(far, lineage.clone()));
        assert!(matches!(call.await.unwrap(), Ok(RaftResponse::Reply(_))));
        server.abort_handle()
    };
    let server = connect().await;
    server.abort();
    settle().await;

    // A heartbeat every 3 s, and every dial is refused.
    let (mut early, mut late) = (0, 0);
    for beat in 0..40 {
        let call = send(&transport, &lineage).await;
        if !script.is_idle() {
            *(if beat < 6 { &mut early } else { &mut late }) += 1;
            let refused = io::ErrorKind::ConnectionRefused.into();
            script.next().send(Err(refused)).ok().unwrap();
        }
        let failed = call.await.unwrap();
        assert!(
            matches!(failed, Err(TransportError::Unreachable(_))),
            "{failed:?}"
        );
        tokio::time::advance(Duration::from_secs(3)).await;
    }
    println!("AUTO_VOTER_OFF dials in the first 18 s {early}, in the next 102 s {late}");
    assert_eq!(
        early, 6,
        "every heartbeat dials while the voter could still cause an election"
    );
    assert!(
        (4..=12).contains(&late),
        "{late} dials for 34 heartbeats (exponential backoff to 15 s)"
    );

    // Forbidden: refused here, without a dial.
    allowed.send_modify(|peers| peers.clear());
    let failed = send(&transport, &lineage).await.await.unwrap();
    let expected = TransportError::Unreachable("automatic Raft peer not authorized".into());
    assert_eq!(failed.unwrap_err(), expected);
    assert!(script.is_idle());

    // Allowed again: that is a new route, so the next call dials whatever wait was left.
    allowed.send_modify(|peers| {
        peers.insert("B".into());
    });
    connect().await;
}

#[tokio::test(start_paused = true)]
async fn permission_denied_parks_policy_checks_and_wakes_immediately_on_policy_watch() {
    let lineage = LineageId {
        n: 1,
        id: uuid::Uuid::new_v4().to_string(),
    };
    let script = Script::default();
    let routes = SwappableRaftDialer::with_dialer(Arc::new(script.clone()));
    let allowed = tokio::sync::watch::Sender::new(std::collections::BTreeSet::<String>::new());
    let policy_calls = Arc::new(AtomicUsize::new(0));
    routes.set_policy_watch(allowed.subscribe());
    let check = allowed.clone();
    let calls = policy_calls.clone();
    let _ = routes.policy.set(Box::new(move |machine| {
        calls.fetch_add(1, Ordering::SeqCst);
        let peers = check.subscribe();
        let allows = peers.borrow().contains(machine);
        allows.then_some(peers)
    }));
    let transport = Arc::new(ClusterTransport::new(
        routes,
        Some((1, lineage.clone())),
        ControlTimings::relay(),
    ));
    transport.set_peers(&PeerRoles {
        voters: [1, 2].into(),
        learners: [].into(),
    });

    // Simulate 180 heartbeats every 2.2s (~6.6 minutes) while peer "B" is unauthorized.
    let expected = TransportError::Unreachable("automatic Raft peer not authorized".into());
    for _ in 0..180 {
        let failed = send(&transport, &lineage).await.await.unwrap();
        assert_eq!(failed.unwrap_err(), expected);
        assert!(script.is_idle(), "unauthorized peer must never dial");
        tokio::time::advance(Duration::from_millis(2200)).await;
    }

    // Backoff schedule over 396s: initial check at t=0, then ~30s, ~90s (+60), ~210s (+120) = 4 checks,
    // instead of 180 unparked 2.2s evaluations.
    let checks = policy_calls.load(Ordering::SeqCst);
    assert!(
        checks <= 6,
        "expected parked PermissionDenied backoff (<= 6 policy checks over 180 heartbeats), got {checks}"
    );

    // Grant authorization right in the middle of the parked backoff window: must wake IMMEDIATELY
    // without advancing time at all.
    allowed.send_modify(|peers| {
        peers.insert("B".into());
    });
    let call = send(&transport, &lineage).await;
    assert!(
        !script.is_idle(),
        "policy watch change must immediately unpark and dial"
    );
    let (near, far) = tokio::io::duplex(1 << 16);
    script.next().send(Ok(Box::pin(near))).ok().unwrap();
    let server = tokio::spawn(answer_as_voter(far, lineage.clone()));
    assert!(matches!(call.await.unwrap(), Ok(RaftResponse::Reply(_))));
    server.abort();
}

#[tokio::test(start_paused = true)]
async fn policy_grant_racing_with_denial_is_not_swallowed_by_park() {
    let lineage = LineageId {
        n: 1,
        id: uuid::Uuid::new_v4().to_string(),
    };
    let script = Script::default();
    let routes = SwappableRaftDialer::with_dialer(Arc::new(script.clone()));
    let allowed = tokio::sync::watch::Sender::new(std::collections::BTreeSet::<String>::new());
    let dialer_for_policy = routes.clone();
    let check = allowed.clone();
    let raced = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _ = routes.policy.set(Box::new(move |machine| {
        // Mirrors start_for_host: subscribe BEFORE reading state, then install watch.
        let peers = check.subscribe();
        dialer_for_policy.set_policy_watch(peers.clone());
        let allows = peers.borrow().contains(machine);
        if !allows && !raced.swap(true, Ordering::SeqCst) {
            // Simulate a concurrent authorization grant landing right after this check evaluated
            // `false` and before `ClusterTransport::call` inserts `DeniedRoute`.
            check.send_modify(|set| {
                set.insert(machine.to_owned());
            });
        }
        allows.then_some(peers)
    }));
    let transport = Arc::new(ClusterTransport::new(
        routes,
        Some((1, lineage.clone())),
        ControlTimings::relay(),
    ));
    transport.set_peers(&PeerRoles {
        voters: [1, 2].into(),
        learners: [].into(),
    });

    // First call returns PermissionDenied, but the pre-check watch already saw the racing grant.
    let failed = send(&transport, &lineage).await.await.unwrap();
    assert_eq!(
        failed.unwrap_err(),
        TransportError::Unreachable("automatic Raft peer not authorized".into())
    );

    // Without advancing time at all, the very next call MUST wake immediately and dial.
    let call = send(&transport, &lineage).await;
    assert!(
        !script.is_idle(),
        "concurrent policy grant during denial must never be swallowed into a 30s park"
    );
    let (near, far) = tokio::io::duplex(1 << 16);
    script.next().send(Ok(Box::pin(near))).ok().unwrap();
    let server = tokio::spawn(answer_as_voter(far, lineage.clone()));
    assert!(matches!(call.await.unwrap(), Ok(RaftResponse::Reply(_))));
    server.abort();
}

/// Audit #6 P1-3 + P0-1 liveness proof: a dialer that resolves its targets as `PenRaftDialer` does
/// makes few Pen dials while `!member.online` and dials at once on `came_online`. A learner that returns
/// unannounced catches up within 20 s, whenever in the probe interval it returns.
#[tokio::test(start_paused = true)]
async fn offline_snapshot_bounds_probes_and_preserves_unannounced_learner_recovery() {
    use super::transport::OFFLINE_PROBE_INTERVAL;

    struct DirectoryGatedDialer {
        peers: Arc<PeerDirectory>,
        bindings: Arc<Bindings>,
        inner: InProcDialer,
        pen_dials: Arc<AtomicUsize>,
    }

    impl RaftDialer for DirectoryGatedDialer {
        fn dial(&self, target: NodeId, addr: &str) -> RaftDialFuture {
            let resolved = self
                .peers
                .resolve_dial_target(target, addr, Some(&self.bindings))
                .ready(target, addr);
            match resolved {
                Ok(_) => {
                    self.pen_dials.fetch_add(1, Ordering::SeqCst);
                    self.inner.dial(target, addr)
                }
                Err(refused) => Box::pin(async move { Err(refused) }),
            }
        }
    }

    // Unannounced at every second of a probe interval, then announced.
    let interval = OFFLINE_PROBE_INTERVAL.as_secs();
    let returns = (0..=interval).map(|second| (120 + second, false));
    for (away, announce) in returns.chain([(120, true)]) {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let router = Arc::new(InProcClusterRouter::default());
        let pen_dials = Arc::new(AtomicUsize::new(0));
        let bindings = Arc::new(Bindings::in_memory());
        let mut cps = Vec::new();
        for (i, dir) in dirs.iter().enumerate() {
            let (id, machine) = (i as u64 + 1, format!("m{}", i + 1));
            let mut config = ControlPlaneConfig::cluster_member(
                dir.path().to_path_buf(),
                machine,
                id,
                "cluster-offline-gate",
                i == 0,
            );
            config.timings = ControlTimings::relay();
            let mk_dialer = || InProcDialer {
                caller_pen_node_id: PEN[i].into(),
                router: router.clone(),
            };
            let cp = ControlPlaneHandle::start_with_dialer(config, Arc::new(mk_dialer()))
                .await
                .unwrap();
            if i == 0 {
                let gated = Arc::new(DirectoryGatedDialer {
                    peers: cp.peers().clone(),
                    bindings: bindings.clone(),
                    inner: mk_dialer(),
                    pen_dials: pen_dials.clone(),
                });
                cp.attach_transport(gated, Some(bindings.clone()));
            }
            cps.push(cp);
        }
        for (cp, other) in [(&cps[0], 1), (&cps[1], 0)] {
            cp.peers().upsert_peer(PeerEndpoint {
                node_id: other as u64 + 1,
                machine_id: format!("m{}", other + 1),
                pen_node_id: PEN[other].into(),
                noise_pub: Some("fixture".into()),
            });
        }
        let lead = cps[0].clone();
        lead.wait_for_leader(Duration::from_secs(60)).await.unwrap();
        lead.sync_pen_snapshot(&[member(PEN[1], false)], &bindings);

        let joining = lead.clone();
        let mut joined = tokio::spawn(async move { joining.add_learner(2, "m2").await });
        assert!(
            tokio::time::timeout(Duration::from_secs(away), &mut joined)
                .await
                .is_err(),
            "offline learner must not join"
        );
        let dials_away = pen_dials.load(Ordering::SeqCst);
        assert!(
            (1..=10).contains(&dials_away),
            "expected bounded <=10 Pen probes in {away} s (1 per 15 s), got {dials_away}"
        );

        // Learner comes back online either unannounced (Signal::Nothing) or announced (came_online).
        router.register(2, cps[1].clone());
        if announce {
            lead.sync_pen_snapshot(&[member(PEN[1], true)], &bindings);
        }
        let back = tokio::time::Instant::now();
        joined.await.unwrap().expect("returning learner caught up");
        let took = back.elapsed();
        if announce {
            assert!(
                took < Duration::from_secs(1),
                "announced return must wake immediately, took {took:?}"
            );
        } else {
            assert!(
                took < Duration::from_secs(20),
                "a learner back unannounced after {away} s must recover within 20 s, took {took:?}"
            );
        }
        for cp in cps {
            cp.shutdown().await;
        }
    }
}
