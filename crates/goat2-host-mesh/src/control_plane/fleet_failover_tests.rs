//! P4-15 and W9-1 through the host's own control-plane handle: the fleet snapshot's control-record
//! fields, and a three-voter failover where every voter keeps its record in a `DiskLogStore`
//! folder and the old leader comes back from that folder alone.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    FleetControlPlane, FleetControlPlaneState as S, FleetControlRole, FleetHome,
};
use goat2_control::node::MetricsView;
use goat2_control::status::MemberRole;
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
        learners: Vec::new(),
        role: Some(MemberRole::Voter),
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

#[test]
fn the_fleet_control_record_reports_this_hosts_role_and_the_learners() {
    let healthy = cp(&active(view(true, true, Some("m1")), Some("m1")));
    assert_eq!(healthy.role, Some(FleetControlRole::Voter));
    assert!(healthy.learner_node_ids.is_empty());

    // learners sorted, cleaned, never a voter twice; Home still counts voters only
    let mut metrics = view(false, false, Some("m1"));
    metrics.learners = vec![
        "m5".into(),
        "m4".into(),
        "m4".into(),
        String::new(),
        "m2".into(),
    ];
    metrics.role = Some(MemberRole::Learner);
    let (c, home) = fleet_control(&active(metrics, Some("m1")));
    let c = c.unwrap();
    assert_eq!(c.learner_node_ids, ["m4", "m5"]);
    assert_eq!(c.role, Some(FleetControlRole::Learner));
    assert_eq!(home.unwrap().voter_count, 3);
    serde_json::to_string(&c).expect("valid on write");

    let mut metrics = view(false, false, Some("m1"));
    metrics.role = Some(MemberRole::Witness);
    assert_eq!(
        cp(&active(metrics, None)).role,
        Some(FleetControlRole::Witness)
    );

    // a node the membership does not name yet has no role
    let mut metrics = view(false, false, None);
    metrics.role = None;
    assert_eq!(cp(&active(metrics, None)).role, None);

    // a failed or superseded record names no role and no learners
    let failed = FleetControlInput {
        state: ControlPlaneState::Failed,
        metrics: None,
        ..active(view(false, false, None), None)
    };
    let c = fleet_control(&failed).0.unwrap();
    assert_eq!((c.role, c.learner_node_ids.len()), (None, 0));
}

const PEN: [&str; 4] = [
    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    "bbbbbbbbbbbbbbbbbbbbbbbbbb",
    "cccccccccccccccccccccccccc",
    "dddddddddddddddddddddddddd",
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
    start_member_in(dir, id, router, bootstrap, Shape::ThreeVoters).await
}

/// Which cluster a member starts in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Voters m1..m3, all campaigning.
    ThreeVoters,
    /// Voters m1..m3 with m3 a witness, and m4 a learner.
    WitnessAndLearner,
}

async fn start_member_in(
    dir: &Path,
    id: NodeId,
    router: &Arc<InProcClusterRouter>,
    bootstrap: bool,
    shape: Shape,
) -> Arc<ControlPlaneHandle> {
    let members = match shape {
        Shape::ThreeVoters => 3,
        Shape::WitnessAndLearner => 4,
    };
    let peers = (1..=members)
        .map(|p| {
            ClusterPeerConfig::new(p, machine(p))
                .with_pen_node_id(pen(p))
                .with_path(VoterPath::Direct)
                .with_voter(p <= 3)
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
    .with_bootstrap_initial_voters(bootstrap)
    .with_campaign(!(shape == Shape::WitnessAndLearner && id == 3));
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

/// Every running member reports one healthy leader, voters m1..m3, learner m4 and its own role.
fn roles_agree(nodes: &BTreeMap<NodeId, Arc<ControlPlaneHandle>>) -> Option<String> {
    let mut leader = None;
    for (id, h) in nodes {
        let v = h.fleet_metadata().0?;
        let role = match id {
            3 => FleetControlRole::Witness,
            4 => FleetControlRole::Learner,
            _ => FleetControlRole::Voter,
        };
        let ok = v.state == S::Healthy
            && v.voter_node_ids == ["m1", "m2", "m3"]
            && v.learner_node_ids == ["m4"]
            && v.role == Some(role);
        if !ok || leader.get_or_insert(v.leader_node_id.clone()?) != v.leader_node_id.as_ref()? {
            return None;
        }
    }
    leader
}

#[tokio::test]
async fn a_witness_and_a_learner_report_their_roles_and_the_learner_recovers_from_disk() {
    let dirs: Vec<tempfile::TempDir> = (0..4).map(|_| tempfile::tempdir().unwrap()).collect();
    let dir = |id: NodeId| dirs[id as usize - 1].path();
    let router = Arc::new(InProcClusterRouter::default());
    let mut nodes = BTreeMap::new();
    for id in [4, 3, 2, 1] {
        let h = start_member_in(dir(id), id, &router, id == 1, Shape::WitnessAndLearner).await;
        router.register(id, h.clone());
        nodes.insert(id, h);
    }

    // 1. the leader adds m4 as a learner; every member reports the same view and its own role
    let first = eventually(
        "members agree on roles, voters and the learner",
        async || roles_agree(&nodes),
    )
    .await;
    // a witness may still lead as a last resort, so only the learner is ruled out
    assert_ne!(first, "m4", "a learner never leads");
    let leader = nodes[&node_of(&first)].clone();
    let (_, home) = leader.fleet_metadata();
    assert_eq!(home, None, "no Home yet");

    // 2. Home and five entries reach every member, the learner included
    let (_, resp) = leader
        .propose(Command::SetHome {
            machine: "m1".into(),
        })
        .await
        .unwrap();
    assert_eq!(resp, Response::HomeSet);
    write_keys(&leader, 0..5).await;
    eventually("every member applies Home and the first five", async || {
        for h in nodes.values() {
            if record(h).await? != expected(0..5) {
                return None;
            }
        }
        Some(())
    })
    .await;
    // Home counts voters only; the learner is listed beside them
    let home = eventually("the learner reports Home", async || {
        nodes[&4].fleet_metadata().1
    })
    .await;
    assert_eq!((home.node_id.as_str(), home.voter_count), ("m1", 3));

    // 3. the learner stops; the voters keep writing without it
    let learner = nodes.remove(&4).unwrap();
    router.unregister(4);
    learner.shutdown().await;
    drop(learner);
    write_keys(&leader, 5..10).await;

    // 4. it starts again from its own control folder, before anyone can reach it: its record
    //    comes back from DiskLogStore with every entry it had and nothing it never received
    let back = start_member_in(dir(4), 4, &router, false, Shape::WitnessAndLearner).await;
    eventually(
        "the restarted learner re-applies its log from disk",
        async || (record(&back).await? == expected(0..5)).then_some(()),
    )
    .await;
    eventually("the restarted learner names itself a learner", async || {
        let v = back.fleet_metadata().0?;
        (v.role == Some(FleetControlRole::Learner) && v.learner_node_ids == ["m4"]).then_some(())
    })
    .await;
    assert_eq!(
        record(&back).await,
        Some(expected(0..5)),
        "nothing it never received"
    );

    // 5. it rejoins and catches up with every committed entry; the roles still agree
    router.register(4, back.clone());
    nodes.insert(4, back);
    eventually("the learner rejoins and catches up", async || {
        for h in nodes.values() {
            if record(h).await? != expected(0..10) {
                return None;
            }
        }
        roles_agree(&nodes)
    })
    .await;

    for h in nodes.values() {
        h.shutdown().await;
    }
}
