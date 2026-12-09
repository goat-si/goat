//! P4-15 and W9-1 through the host's own control-plane handle: the fleet snapshot's control-record
//! fields, and a three-voter failover where every voter keeps its record in a `DiskLogStore`
//! folder and the old leader comes back from that folder alone.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{FleetControlPlane, FleetControlPlaneState as S, FleetHome};
use goat2_control::node::MetricsView;
use goat2_control::{Command, NodeId, Response, VoterPath};

use super::test_cluster::{InProcClusterRouter, InProcDialer, fast_timings};
use crate::control_plane::status::{FleetControlInput, fleet_control};
use crate::control_plane::{
    ClusterPeerConfig, ControlPlaneConfig, ControlPlaneHandle, ControlPlaneState, RaftServiceHealth,
};

fn view(leading: bool, quorum_fresh: bool, leader: Option<&str>) -> MetricsView {
    MetricsView {
        term: 4,
        leader: leader.map(str::to_owned),
        leading,
        quorum_fresh,
        voters: vec!["m2".into(), "m1".into(), "m3".into(), String::new()],
    }
}

fn active(metrics: MetricsView, home: Option<&str>) -> FleetControlInput {
    FleetControlInput {
        state: ControlPlaneState::Active,
        error: None,
        metrics: Some(metrics),
        home: home.map(str::to_owned),
        superseded: false,
        raft_service: Some(RaftServiceHealth::registered(0)),
    }
}

fn cp(input: &FleetControlInput) -> FleetControlPlane {
    let (cp, home) = fleet_control(input);
    let cp = cp.expect("control plane sent");
    // whatever the host builds, every reader accepts
    serde_json::to_string(&cp).expect("valid on write");
    if let Some(home) = home {
        serde_json::to_string(&home).expect("valid on write");
    }
    cp
}

#[test]
fn the_fleet_control_record_follows_the_handle_and_its_metrics() {
    for state in [ControlPlaneState::Disabled, ControlPlaneState::Stopped] {
        let input = FleetControlInput {
            state,
            ..active(view(true, true, Some("m1")), Some("m1"))
        };
        assert_eq!(fleet_control(&input), (None, None), "{state:?}");
    }
    let no_metrics = FleetControlInput {
        metrics: None,
        ..active(view(true, true, Some("m1")), None)
    };
    assert_eq!(fleet_control(&no_metrics), (None, None));

    let failed = FleetControlInput {
        state: ControlPlaneState::Failed,
        error: Some("x".repeat(600)),
        metrics: None,
        ..active(view(false, false, None), None)
    };
    let (failed_cp, failed_home) = fleet_control(&failed);
    let failed_cp = failed_cp.unwrap();
    assert_eq!(failed_cp.state, S::Failed);
    assert_eq!(failed_cp.error.as_deref().map(str::len), Some(512));
    assert_eq!(failed_home, None);

    let superseded = FleetControlInput {
        state: ControlPlaneState::Superseded,
        metrics: None,
        ..active(view(false, false, None), None)
    };
    assert_eq!(cp(&superseded).state, S::Superseded);
    assert!(cp(&superseded).superseded);

    // a leader with a fresh majority: healthy, voters sorted and cleaned, Home sent
    let healthy = active(view(true, true, Some("m1")), Some("m1"));
    let (c, home) = fleet_control(&healthy);
    let c = c.unwrap();
    assert_eq!(c.state, S::Healthy);
    assert_eq!(c.term, Some(4));
    assert_eq!(c.leader_node_id.as_deref(), Some("m1"));
    assert_eq!(c.home_node_id.as_deref(), Some("m1"));
    assert_eq!(c.voter_node_ids, ["m1", "m2", "m3"]);
    assert_eq!(c.has_quorum, Some(true));
    assert_eq!(c.raft_service_healthy, Some(true));
    assert_eq!(
        home,
        Some(FleetHome {
            node_id: "m1".into(),
            voter_count: 3,
            voter_node_ids: vec!["m1".into(), "m2".into(), "m3".into()],
            healthy: Some(true),
        })
    );

    // a leader nobody answers
    let lost = active(view(true, false, Some("m1")), Some("m1"));
    let (c, home) = fleet_control(&lost);
    assert_eq!(c.as_ref().unwrap().state, S::QuorumLost);
    assert_eq!(c.unwrap().has_quorum, Some(false));
    assert_eq!(home.unwrap().healthy, Some(false));

    // a follower only knows who leads, never the quorum
    let follower = cp(&active(view(false, false, Some("m2")), None));
    assert_eq!((follower.state, follower.has_quorum), (S::Healthy, None));
    assert_eq!(
        cp(&active(view(false, false, None), None)).state,
        S::NoLeader
    );

    // the Pen service stream
    let mut reconnecting = active(view(false, false, Some("m2")), None);
    reconnecting.raft_service = Some(RaftServiceHealth::reconnecting(2, "dial failed"));
    let c = cp(&reconnecting);
    assert_eq!(
        (c.state, c.raft_service_healthy),
        (S::Reconnecting, Some(false))
    );
    let mut service_failed = active(view(false, false, Some("m2")), None);
    service_failed.raft_service = Some(RaftServiceHealth::failed(5, "gave up"));
    let c = cp(&service_failed);
    assert_eq!((c.state, c.error.as_deref()), (S::Failed, Some("gave up")));
    let mut unregistered = active(view(false, false, Some("m2")), None);
    unregistered.raft_service = Some(RaftServiceHealth::unregistered());
    assert_eq!(cp(&unregistered).raft_service_healthy, None);

    // a newer lineage seen while running
    let mut newer = active(view(true, true, Some("m1")), Some("m1"));
    newer.superseded = true;
    let c = cp(&newer);
    assert_eq!((c.state, c.superseded), (S::Superseded, true));
}

const PEN: [&str; 3] = [
    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    "bbbbbbbbbbbbbbbbbbbbbbbbbb",
    "cccccccccccccccccccccccccc",
];

fn machine(id: NodeId) -> String {
    format!("m{id}")
}

fn pen(id: NodeId) -> &'static str {
    PEN[id as usize - 1]
}

async fn start_member(
    dir: &Path,
    id: NodeId,
    router: &Arc<InProcClusterRouter>,
    bootstrap: bool,
) -> Arc<ControlPlaneHandle> {
    let peers = (1..=3)
        .map(|p| {
            ClusterPeerConfig::new(p, machine(p))
                .with_pen_node_id(pen(p))
                .with_path(VoterPath::Direct)
        })
        .collect();
    let mut cfg = ControlPlaneConfig::cluster_member(
        dir.to_path_buf(),
        machine(id),
        id,
        "cluster-disk",
        false,
    )
    .with_peers(peers)
    .with_bootstrap_initial_voters(bootstrap);
    cfg.timings = fast_timings();
    ControlPlaneHandle::start_with_dialer(
        cfg,
        Arc::new(InProcDialer {
            caller_pen_node_id: pen(id).into(),
            router: router.clone(),
        }),
    )
    .await
    .expect("control plane starts")
}

/// Polls `probe` until it answers, failing after 15 s with `what`.
async fn eventually<T>(what: &str, mut probe: impl AsyncFnMut() -> Option<T>) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(found) = probe().await {
            return found;
        }
        // discipline-allow: test-wall-clock bounded poll on Raft convergence, no fake child; the 15 s cap only fails a stuck cluster
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        // discipline-allow: test-fixed-sleep poll interval between condition checks, never a read-after-sleep
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn key(i: usize) -> String {
    format!("desired-{i:02}")
}

async fn write_keys(leader: &ControlPlaneHandle, range: std::ops::Range<usize>) {
    for i in range {
        let (_, resp) = leader
            .propose(Command::DesiredSet {
                key: key(i),
                spec_json: format!("{{\"n\":{i}}}"),
                expected: None,
            })
            .await
            .expect("committed on the leader");
        assert!(matches!(resp, Response::Desired { .. }), "{resp:?}");
    }
}

/// The applied record a voter holds: Home and every desired key with its spec.
async fn record(h: &ControlPlaneHandle) -> Option<(Option<String>, Vec<(String, String)>)> {
    let node = h.node()?;
    Some(
        node.read(|s| {
            (
                s.home.clone(),
                s.desired
                    .iter()
                    .map(|(k, d)| (k.clone(), d.spec_json.clone()))
                    .collect(),
            )
        })
        .await,
    )
}

fn expected(range: std::ops::Range<usize>) -> (Option<String>, Vec<(String, String)>) {
    (
        Some("m1".into()),
        range.map(|i| (key(i), format!("{{\"n\":{i}}}"))).collect(),
    )
}

/// Every running voter reports the same healthy leader and all three voters; returns that leader.
fn agreed_leader(nodes: &BTreeMap<NodeId, Arc<ControlPlaneHandle>>) -> Option<String> {
    let views: Vec<FleetControlPlane> = nodes
        .values()
        .map(|h| h.fleet_metadata().0)
        .collect::<Option<_>>()?;
    let leader = views.first()?.leader_node_id.clone()?;
    views
        .iter()
        .all(|v| {
            v.state == S::Healthy
                && v.leader_node_id.as_deref() == Some(leader.as_str())
                && v.voter_node_ids == ["m1", "m2", "m3"]
        })
        .then_some(leader)
}

fn node_of(machine_id: &str) -> NodeId {
    machine_id[1..].parse().expect("m<id>")
}

#[tokio::test]
async fn three_voters_on_disk_fail_over_and_the_old_leader_rejoins_with_every_committed_entry() {
    let dirs: Vec<tempfile::TempDir> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let dir = |id: NodeId| dirs[id as usize - 1].path();
    let router = Arc::new(InProcClusterRouter::default());
    let mut nodes = BTreeMap::new();
    // followers first, then node 1 bootstraps the three voters
    for id in [2, 3, 1] {
        let h = start_member(dir(id), id, &router, id == 1).await;
        router.register(id, h.clone());
        nodes.insert(id, h);
    }

    // 1. election: all three agree on one leader (seen through the fleet snapshot's fields)
    let first = eventually("three voters agree on a leader", async || {
        agreed_leader(&nodes)
    })
    .await;
    let old = node_of(&first);
    let leader = nodes[&old].clone();
    let (lead_view, _) = leader.fleet_metadata();
    let lead_view = lead_view.unwrap();
    assert_eq!(lead_view.has_quorum, Some(true));
    let old_term = lead_view.term.expect("term");
    for (id, h) in &nodes {
        if *id != old {
            assert_eq!(
                h.fleet_metadata().0.unwrap().has_quorum,
                None,
                "follower {id}"
            );
        }
    }

    // 2. replication: Home and five entries reach every voter
    let (_, resp) = leader
        .propose(Command::SetHome {
            machine: "m1".into(),
        })
        .await
        .unwrap();
    assert_eq!(resp, Response::HomeSet);
    write_keys(&leader, 0..5).await;
    eventually("every voter applies Home and the first five", async || {
        for h in nodes.values() {
            if record(h).await? != expected(0..5) {
                return None;
            }
        }
        Some(())
    })
    .await;
    let applied_before = leader
        .health_snapshot()
        .await
        .last_applied_index
        .expect("applied");
    eventually("every voter reports Home", async || {
        nodes
            .values()
            .all(|h| {
                h.fleet_metadata().1.is_some_and(|home| {
                    home.node_id == "m1" && home.voter_node_ids == ["m1", "m2", "m3"]
                })
            })
            .then_some(())
    })
    .await;

    // 3. the leader stops: unreachable, its node shut down, the handle gone
    router.unregister(old);
    leader.shutdown().await;
    drop(leader);
    nodes.remove(&old);

    // 4. the two survivors elect a new leader in a later term and keep writing
    let second = eventually("the survivors elect a new leader", async || {
        agreed_leader(&nodes).filter(|l| *l != first)
    })
    .await;
    let new_leader = nodes[&node_of(&second)].clone();
    let new_view = new_leader.fleet_metadata().0.unwrap();
    assert!(new_view.term.unwrap() > old_term, "{new_view:?}");
    assert_eq!(new_view.has_quorum, Some(true));
    write_keys(&new_leader, 5..10).await;

    // 5. the old leader starts again from its control folder alone, before anyone can reach it:
    //    it re-applies its own committed log from DiskLogStore and has nothing it never received
    let back = start_member(dir(old), old, &router, false).await;
    eventually(
        "the restarted voter re-applies its log from disk",
        async || (record(&back).await? == expected(0..5)).then_some(()),
    )
    .await;
    // its metrics (published once its Raft core runs) report the restored position and term
    eventually("the restarted voter reports its restored log", async || {
        let restored = back.health_snapshot().await;
        (restored.last_applied_index >= Some(applied_before)
            && restored.term >= Some(old_term)
            && restored.voters == 3)
            .then_some(())
    })
    .await;
    assert_eq!(
        record(&back).await,
        Some(expected(0..5)),
        "nothing it never received"
    );

    // 6. it rejoins: every voter holds all ten entries and Home, and they agree on one leader
    router.register(old, back.clone());
    nodes.insert(old, back);
    eventually("the old leader rejoins and catches up", async || {
        for h in nodes.values() {
            if record(h).await? != expected(0..10) {
                return None;
            }
        }
        agreed_leader(&nodes)
    })
    .await;
    for (id, h) in &nodes {
        let view = h.fleet_metadata().0.unwrap();
        assert!(view.term.unwrap() > old_term, "node {id}: {view:?}");
        assert_eq!(view.home_node_id.as_deref(), Some("m1"), "node {id}");
    }

    for h in nodes.values() {
        h.shutdown().await;
    }
}
