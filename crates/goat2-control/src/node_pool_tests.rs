//! The format gate: a voter change and a newer-format (Pool) entry never pass their checks at
//! once, in either order and across a change of leader. Each test stops one side right after its
//! check, while it holds the gate, and runs the other side then.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openraft::async_runtime::WatchReceiver;
use openraft::{BasicNode, ServerState};
use tokio::sync::Notify;

use super::{ControlNode, ControlTimings, GatePause, GateStep, NodeConfig, ProposeError};
use crate::state::{Command, LineageId, Response};
use crate::store::{MemLogStore, StateMachineStore};
use crate::transport::{ControlTransport, RaftRequest, RaftResponse, TransportError};
use crate::types::NodeId;

#[derive(Default)]
struct InMemCluster {
    nodes: Mutex<BTreeMap<NodeId, Arc<ControlNode>>>,
}

impl ControlTransport for InMemCluster {
    async fn call(
        &self,
        target: NodeId,
        _addr: &str,
        request: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        let node = self
            .nodes
            .lock()
            .unwrap()
            .get(&target)
            .cloned()
            .ok_or_else(|| TransportError::Unreachable(format!("unknown node {target}")))?;
        Ok(node.handle(request).await)
    }
}

async fn start_node(cluster: &Arc<InMemCluster>, id: NodeId) -> Arc<ControlNode> {
    let timings = ControlTimings {
        heartbeat_ms: 80,
        election_min_ms: 250,
        election_max_ms: 450,
    };
    let node = Arc::new(
        ControlNode::start(
            NodeConfig::voter(id, LineageId::first(), timings),
            cluster.clone(),
            MemLogStore::default(),
            StateMachineStore::default(),
            crate::node::system_clock(),
        )
        .await
        .expect("start node"),
    );
    cluster.nodes.lock().unwrap().insert(id, node.clone());
    node
}

async fn leader_of(nodes: &[Arc<ControlNode>]) -> Arc<ControlNode> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        for n in nodes {
            let m = n.raft().metrics().borrow_watched().clone();
            if m.state == ServerState::Leader
                && nodes
                    .iter()
                    .all(|o| o.raft().metrics().borrow_watched().current_leader == Some(n.id()))
            {
                return n.clone();
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "no leader in time");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn retry<T>(mut f: impl AsyncFnMut() -> Result<T, ProposeError>) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match f().await {
            Ok(v) => return v,
            Err(err) => {
                assert!(tokio::time::Instant::now() < deadline, "{err}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

/// Voters 1-3 that recorded format 2, and learner 4 that did not (an older build).
async fn record_with_an_old_learner() -> (Arc<InMemCluster>, Vec<Arc<ControlNode>>, Arc<ControlNode>)
{
    let cluster = Arc::new(InMemCluster::default());
    let mut nodes = Vec::new();
    for id in [1u64, 2, 3] {
        nodes.push(start_node(&cluster, id).await);
    }
    nodes[0]
        .initialize(BTreeMap::from([
            (1, BasicNode::new("m1")),
            (2, BasicNode::new("m2")),
            (3, BasicNode::new("m3")),
        ]))
        .await
        .expect("initialize");
    leader_of(&nodes).await;
    for n in &nodes {
        retry(async || n.record_entry_format().await).await;
    }
    let old = start_node(&cluster, 4).await;
    let leader = leader_of(&nodes).await;
    retry(async || leader.add_learner(4, "m4").await).await;
    (cluster, nodes, old)
}

fn claim() -> Command {
    Command::PoolMainClaim {
        bot_id: "goat".into(),
        machine: "m-a".into(),
        node: 1,
    }
}

/// The leader and one other voter, with the old learner in place of the third.
fn with_old(leader: &ControlNode, nodes: &[Arc<ControlNode>]) -> BTreeSet<NodeId> {
    let other = nodes.iter().find(|n| n.id() != leader.id()).unwrap().id();
    [leader.id(), other, 4].into()
}

fn pause_at(node: &ControlNode, step: GateStep) -> (Arc<Notify>, Arc<Notify>) {
    let (reached, resume) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    *node.gate_pause.lock().unwrap() = Some(GatePause {
        step,
        reached: reached.clone(),
        resume: resume.clone(),
    });
    (reached, resume)
}

#[tokio::test]
async fn a_pool_entry_waits_for_a_voter_change_that_passed_its_check_and_is_then_refused() {
    let (_cluster, nodes, old) = record_with_an_old_learner().await;
    let leader = leader_of(&nodes).await;
    // The voter change passes its check (no Pool state yet) and stops before it changes anything.
    let (reached, resume) = pause_at(&leader, GateStep::VotersChecked);
    let change = tokio::spawn({
        let leader = leader.clone();
        let voters = with_old(&leader, &nodes);
        async move { leader.set_voters(voters).await }
    });
    reached.notified().await;
    let entry = tokio::spawn({
        let leader = leader.clone();
        async move { leader.propose(claim()).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!entry.is_finished(), "the Pool entry waits for the gate");
    resume.notify_one();
    change
        .await
        .unwrap()
        .expect("the voter change goes through");
    let err = entry.await.unwrap().unwrap_err();
    assert!(
        matches!(
            err,
            ProposeError::FormatNotReady {
                node: 4,
                version: 2
            }
        ),
        "{err}"
    );
    for n in nodes.iter().chain([&old]) {
        assert!(n.read(|s| s.pool.is_empty()).await);
    }
    for n in nodes.iter().chain([&old]) {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn a_voter_change_waits_for_a_pool_entry_that_passed_its_check_and_is_then_refused() {
    let (_cluster, nodes, old) = record_with_an_old_learner().await;
    let leader = leader_of(&nodes).await;
    let (reached, resume) = pause_at(&leader, GateStep::EntryChecked);
    let entry = tokio::spawn({
        let leader = leader.clone();
        async move { leader.propose(claim()).await }
    });
    reached.notified().await;
    let change = tokio::spawn({
        let leader = leader.clone();
        let voters = with_old(&leader, &nodes);
        async move { leader.set_voters(voters).await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!change.is_finished(), "the voter change waits for the gate");
    resume.notify_one();
    let (_, answer) = entry.await.unwrap().expect("the Pool entry is written");
    assert!(matches!(answer, Response::PoolMain { won: true, .. }));
    let err = change.await.unwrap().unwrap_err();
    assert!(
        matches!(
            err,
            ProposeError::FormatNotReady {
                node: 4,
                version: 2
            }
        ),
        "{err}"
    );
    let voters: BTreeSet<NodeId> = leader
        .raft()
        .metrics()
        .borrow_watched()
        .membership_config
        .membership()
        .voter_ids()
        .collect();
    assert!(!voters.contains(&4));
    for n in nodes.iter().chain([&old]) {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn a_new_leader_sees_the_pool_entry_of_the_last_one_before_it_changes_voters() {
    let (_cluster, nodes, old) = record_with_an_old_learner().await;
    let first = leader_of(&nodes).await;
    let (_, answer) = first.propose(claim()).await.unwrap();
    assert!(matches!(answer, Response::PoolMain { won: true, .. }));
    // Leadership moves right after the write.
    let next_id = nodes.iter().find(|n| n.id() != first.id()).unwrap().id();
    first
        .raft()
        .trigger()
        .transfer_leader(next_id)
        .await
        .unwrap();
    let next = loop {
        let l = leader_of(&nodes).await;
        if l.id() != first.id() {
            break l;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    let err = next.set_voters(with_old(&next, &nodes)).await.unwrap_err();
    assert!(
        matches!(
            err,
            ProposeError::FormatNotReady {
                node: 4,
                version: 2
            }
        ),
        "{err}"
    );
    for n in nodes.iter().chain([&old]) {
        n.shutdown().await;
    }
}
