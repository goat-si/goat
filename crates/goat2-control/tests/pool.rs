//! The Pool's main bot on a real three-voter record: two machines claim at once through their own
//! nodes (forwarded to the leader), exactly one wins, the other gets the winner, and every replica
//! ends with the same Pool.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_control::state::{Command, LineageId, Response};
use goat2_control::store::{MemLogStore, StateMachineStore};
use goat2_control::transport::{ControlTransport, RaftRequest, RaftResponse, TransportError};
use goat2_control::{ControlNode, ControlTimings, NodeConfig, NodeId};
use openraft::BasicNode;
use openraft::ServerState;
use openraft::async_runtime::WatchReceiver;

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

async fn three_voters() -> Vec<Arc<ControlNode>> {
    let cluster = Arc::new(InMemCluster::default());
    let timings = ControlTimings {
        heartbeat_ms: 80,
        election_min_ms: 250,
        election_max_ms: 450,
    };
    let mut nodes = Vec::new();
    for id in [1u64, 2, 3] {
        let node = Arc::new(
            ControlNode::start(
                NodeConfig::voter(id, LineageId::first(), timings),
                cluster.clone(),
                MemLogStore::default(),
                StateMachineStore::default(),
                goat2_control::node::system_clock(),
            )
            .await
            .expect("start node"),
        );
        cluster.nodes.lock().unwrap().insert(id, node.clone());
        nodes.push(node);
    }
    nodes[0]
        .initialize(BTreeMap::from([
            (1, BasicNode::new("m1")),
            (2, BasicNode::new("m2")),
            (3, BasicNode::new("m3")),
        ]))
        .await
        .expect("initialize");
    nodes
}

async fn leader(nodes: &[Arc<ControlNode>]) -> NodeId {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        for n in nodes {
            let m = n.raft().metrics().borrow_watched().clone();
            if m.state == ServerState::Leader
                && nodes
                    .iter()
                    .all(|o| o.raft().metrics().borrow_watched().current_leader == Some(n.id()))
            {
                return n.id();
            }
        }
        assert!(tokio::time::Instant::now() < deadline, "no leader in time");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Proposes through `node` (forwarded when it is not the leader), retrying while a new leader
/// starts its term, as the host's join retries.
async fn propose(node: &ControlNode, cmd: Command) -> (u64, Response) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match node.propose_or_forward(cmd.clone()).await {
            Ok(done) => return done,
            Err(err) => {
                assert!(tokio::time::Instant::now() < deadline, "{err}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

async fn applied_everywhere(nodes: &[Arc<ControlNode>], index: u64) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    for n in nodes {
        loop {
            let applied = n
                .raft()
                .metrics()
                .borrow_watched()
                .last_applied
                .map_or(0, |l| l.index);
            if applied >= index {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "not applied in time"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn two_machines_claiming_the_main_at_once_leave_one_winner_on_every_replica() {
    for round in 0..5 {
        let nodes = three_voters().await;
        let leader_id = leader(&nodes).await;
        // Both claimants are followers, so both claims are forwarded and race at the leader.
        let followers: Vec<_> = nodes
            .iter()
            .filter(|n| n.id() != leader_id)
            .cloned()
            .collect();
        let claim = |machine: &str| Command::PoolMainClaim {
            bot_id: "goat".into(),
            machine: machine.into(),
        };
        let ((ia, ra), (ib, rb)) = tokio::join!(
            propose(&followers[0], claim("m-a")),
            propose(&followers[1], claim("m-b")),
        );
        let answers = [ra, rb];
        let winners: Vec<_> = answers
            .iter()
            .filter_map(|r| match r {
                Response::PoolMain {
                    machine, won: true, ..
                } => Some(machine.clone()),
                Response::PoolMain { won: false, .. } => None,
                other => panic!("round {round}: unexpected {other:?}"),
            })
            .collect();
        assert_eq!(winners.len(), 1, "round {round}: {answers:?}");
        let winner = &winners[0];
        // The loser was told who won.
        for r in &answers {
            let Response::PoolMain { machine, .. } = r else {
                unreachable!()
            };
            assert_eq!(machine, winner, "round {round}");
        }
        applied_everywhere(&nodes, ia.max(ib)).await;
        let mut pools = Vec::new();
        for n in &nodes {
            pools.push(n.read(|s| s.pool.clone()).await);
        }
        assert!(pools.windows(2).all(|w| w[0] == w[1]), "round {round}");
        assert_eq!(&pools[0].main.as_ref().unwrap().machine, winner);

        // The winner's retry is still won; the loser's retry still loses.
        let loser = if winner == "m-a" { "m-b" } else { "m-a" };
        assert!(matches!(
            propose(&nodes[0], claim(winner)).await.1,
            Response::PoolMain { won: true, .. }
        ));
        assert!(matches!(
            propose(&nodes[2], claim(loser)).await.1,
            Response::PoolMain { won: false, .. }
        ));

        // Two machines importing a member with the same name at once get two names.
        let import = |machine: &str, label: &str| Command::PoolMemberImport {
            machine: machine.into(),
            machine_label: label.into(),
            bot_id: "bot-ops".into(),
            name: "Ops".into(),
        };
        let ((_, a), (ib, b)) = tokio::join!(
            propose(&followers[0], import("m-a", "alpha")),
            propose(&followers[1], import("m-b", "beta")),
        );
        let names: std::collections::BTreeSet<_> = [a, b]
            .into_iter()
            .map(|r| match r {
                Response::PoolMember {
                    name,
                    created: true,
                    ..
                } => name,
                other => panic!("round {round}: {other:?}"),
            })
            .collect();
        assert_eq!(names.len(), 2, "round {round}: {names:?}");
        assert!(names.contains("Ops"), "round {round}: {names:?}");
        applied_everywhere(&nodes, ib).await;
        for n in &nodes {
            n.shutdown().await;
        }
    }
}
