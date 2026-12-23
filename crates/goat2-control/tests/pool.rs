//! The Pool's main bot on a real three-voter record: two machines claim at once through their own
//! nodes (forwarded to the leader), exactly one wins, the other gets the winner, and every replica
//! ends with the same Pool.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_control::node::ProposeError;
use goat2_control::state::{Command, LineageId, Response};
use goat2_control::store::{MemLogStore, StateMachineStore};
use goat2_control::transport::{ControlTransport, RaftRequest, RaftResponse, TransportError};
use goat2_control::{ControlNode, ControlTimings, NodeConfig, NodeId};
use openraft::BasicNode;
use openraft::ServerState;
use openraft::async_runtime::WatchReceiver;

mod support;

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
            support::Network::new(cluster.clone(), timings, module_path!()),
            MemLogStore::default(),
            StateMachineStore::default(),
            goat2_control::node::system_clock(),
        )
        .await
        .expect("start node"),
    );
    cluster.nodes.lock().unwrap().insert(id, node.clone());
    node
}

async fn three_voters() -> Vec<Arc<ControlNode>> {
    three_voters_in(&Arc::new(InMemCluster::default())).await
}

async fn three_voters_in(cluster: &Arc<InMemCluster>) -> Vec<Arc<ControlNode>> {
    let mut nodes = Vec::new();
    for id in [1u64, 2, 3] {
        nodes.push(start_node(cluster, id).await);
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

/// Records the node's entry format, retrying while the first leader starts its term.
async fn record_format(node: &ControlNode) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while let Err(err) = node.record_entry_format().await {
        assert!(tokio::time::Instant::now() < deadline, "{err}");
        tokio::time::sleep(Duration::from_millis(50)).await;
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
        for n in &nodes {
            record_format(n).await;
        }
        // Both claimants are followers, so both claims are forwarded and race at the leader.
        let followers: Vec<_> = nodes
            .iter()
            .filter(|n| n.id() != leader_id)
            .cloned()
            .collect();
        // Formed by three voters together: no founder, so the first committed claim wins.
        let claim = |machine: &str, node: NodeId| Command::PoolMainClaim {
            bot_id: "goat".into(),
            machine: machine.into(),
            node,
        };
        let (a_id, b_id) = (followers[0].id(), followers[1].id());
        let ((ia, ra), (ib, rb)) = tokio::join!(
            propose(&followers[0], claim("m-a", a_id)),
            propose(&followers[1], claim("m-b", b_id)),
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
        let (loser, loser_id, winner_id) = if winner == "m-a" {
            ("m-b", b_id, a_id)
        } else {
            ("m-a", a_id, b_id)
        };
        assert!(matches!(
            propose(&nodes[0], claim(winner, winner_id)).await.1,
            Response::PoolMain { won: true, .. }
        ));
        assert!(matches!(
            propose(&nodes[2], claim(loser, loser_id)).await.1,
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

/// A voter that has not recorded format 2 (a build from before the Pool) would skip a Pool entry
/// and, once leader, accept a second main: no Pool entry is written while it votes, through the
/// leader or forwarded, and it may not become a voter once the Pool is in use.
#[tokio::test]
async fn no_pool_entry_is_written_while_a_voter_cannot_read_it() {
    let cluster = Arc::new(InMemCluster::default());
    let nodes = three_voters_in(&cluster).await;
    leader(&nodes).await;
    // Node 3 stands for an older build: it never records a format.
    for n in nodes.iter().filter(|n| n.id() != 3) {
        record_format(n).await;
    }
    let claim = Command::PoolMainClaim {
        bot_id: "goat".into(),
        machine: "m-a".into(),
        node: 1,
    };
    for n in &nodes {
        let err = n.propose_or_forward(claim.clone()).await.unwrap_err();
        assert!(
            matches!(
                err,
                ProposeError::FormatNotReady {
                    node: 3,
                    version: 2
                }
            ),
            "node {}: {err}",
            n.id()
        );
    }
    for n in &nodes {
        assert!(n.read(|s| s.pool.is_empty()).await);
    }
    // Format-1 writes go on as before.
    propose(
        &nodes[0],
        Command::SetHome {
            machine: "m1".into(),
        },
    )
    .await;

    // Once it records the format, the claim is written.
    record_format(&nodes[2]).await;
    let (index, answer) = propose(&nodes[2], claim).await;
    assert!(matches!(answer, Response::PoolMain { won: true, .. }));
    applied_everywhere(&nodes, index).await;

    // A learner that has not recorded the format cannot be made a voter now.
    let now_leader = leader(&nodes).await;
    let leader_node = nodes.iter().find(|n| n.id() == now_leader).unwrap();
    let learner = start_node(&cluster, 9).await;
    leader_node.add_learner(9, "m9").await.unwrap();
    let voters: BTreeSet<NodeId> = [1, 2, 9].into();
    let err = leader_node.set_voters(voters).await.unwrap_err();
    assert!(
        matches!(
            err,
            ProposeError::FormatNotReady {
                node: 9,
                version: 2
            }
        ),
        "{err}"
    );
    learner.shutdown().await;
    for n in &nodes {
        n.shutdown().await;
    }
}

/// A record formed by one machine: it is the founder as soon as it records its format, before any
/// machine can join; a machine it admits waits for it, then loses to it.
#[tokio::test]
async fn the_machine_that_formed_the_record_decides_the_main_first() {
    let cluster = Arc::new(InMemCluster::default());
    let founder = start_node(&cluster, 1).await;
    founder
        .initialize(BTreeMap::from([(1, BasicNode::new("m1"))]))
        .await
        .expect("initialize");
    leader(std::slice::from_ref(&founder)).await;
    record_format(&founder).await;
    assert_eq!(founder.read(|s| s.pool_founder()).await, Some(1));

    let joiner = start_node(&cluster, 2).await;
    founder.add_learner(2, "m2").await.unwrap();
    record_format(&joiner).await;
    let claim = |machine: &str, node: NodeId| Command::PoolMainClaim {
        bot_id: "goat".into(),
        machine: machine.into(),
        node,
    };
    // The joiner is faster than the founder's own claim: it waits, nothing is decided.
    let (_, answer) = propose(&joiner, claim("m2", 2)).await;
    assert_eq!(answer, Response::PoolMainWait { founder: 1 });
    let (_, answer) = propose(&founder, claim("m1", 1)).await;
    assert!(matches!(answer, Response::PoolMain { won: true, .. }));
    let (index, answer) = propose(&joiner, claim("m2", 2)).await;
    assert!(
        matches!(answer, Response::PoolMain { won: false, ref machine, .. } if machine == "m1")
    );
    applied_everywhere(&[founder.clone(), joiner.clone()], index).await;
    joiner.shutdown().await;
    founder.shutdown().await;
}
