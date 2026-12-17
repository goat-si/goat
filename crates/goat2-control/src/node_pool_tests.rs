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

#[tokio::test]
async fn auto_record_never_superseded_by_request_or_reply() {
    let cluster = Arc::new(InMemCluster::default());
    let auto = LineageId {
        n: 1,
        id: "00367b68-60ef-4499-831b-c9af71b92617".into(),
    };
    let higher = auto.next("other");
    let mut nodes = vec![];
    for (id, lineage) in [(1, auto.clone()), (2, higher.clone())] {
        let node = Arc::new(
            ControlNode::start(
                NodeConfig::voter(id, lineage, ControlTimings::direct()),
                cluster.clone(),
                MemLogStore::default(),
                StateMachineStore::default(),
                crate::node::system_clock(),
            )
            .await
            .unwrap(),
        );
        cluster.nodes.lock().unwrap().insert(id, node.clone());
        nodes.push(node);
    }
    let node = &nodes[0];
    let response = node
        .handle(RaftRequest {
            lineage: higher,
            rpc: crate::RaftRpc::ControlWatch {
                from: 2,
                since_index: 0,
            },
        })
        .await;
    assert!(matches!(response, RaftResponse::OtherLineage { .. }));
    assert!(node.superseded().borrow().is_none());
    assert!(matches!(
        node.watch_from_peer(2, "B", 0).await,
        Err(crate::WatchError::Transport(_))
    ));
    assert!(matches!(
        node.propose_via_peer(2, "B", claim()).await,
        Err(crate::ForwardError::Transport(_))
    ));
    assert!(node.superseded().borrow().is_none());
    cluster.nodes.lock().unwrap().clear();
    for n in nodes {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn auto_record_refuses_unsolicited_learner_election() {
    let cluster = Arc::new(InMemCluster::default());
    let lineage = LineageId {
        n: 1,
        id: "00367b68-60ef-4499-831b-c9af71b92617".into(),
    };
    let node = ControlNode::start(
        NodeConfig::voter(1, lineage.clone(), ControlTimings::direct()),
        cluster,
        MemLogStore::default(),
        StateMachineStore::default(),
        crate::node::system_clock(),
    )
    .await
    .unwrap();
    let request = RaftRequest {
        lineage,
        rpc: crate::RaftRpc::Vote(openraft::raft::VoteRequest::new(
            openraft::Vote::new(99, 2),
            None,
        )),
    };
    let reply = node.handle(request).await;
    assert!(!matches!(
        reply,
        RaftResponse::Reply(crate::RaftReply::Vote(Ok(_)))
    ));
    assert_ne!(node.raft().metrics().borrow_watched().current_term, 99);
    node.shutdown().await;
}

#[tokio::test]
async fn auto_record_committed_learner_only_forwards_own_claims() {
    use crate::state::{HubCommand, entry_format_key};
    use crate::{ControlAccess, ControlProposeReply, RaftReply, RaftRpc};
    let cluster = Arc::new(InMemCluster::default());
    let lineage = LineageId {
        n: 1,
        id: "00367b68-60ef-4499-831b-c9af71b92617".into(),
    };
    let mut nodes = vec![];
    for id in [1, 2] {
        let mut cfg = NodeConfig::voter(id, lineage.clone(), ControlTimings::direct());
        cfg.authorizer = Some(Arc::new(|from, access| {
            from == 1 && access == ControlAccess::BootstrapReplication
        }));
        let node = Arc::new(
            ControlNode::start(
                cfg,
                cluster.clone(),
                MemLogStore::default(),
                StateMachineStore::default(),
                crate::node::system_clock(),
            )
            .await
            .unwrap(),
        );
        cluster.nodes.lock().unwrap().insert(id, node.clone());
        nodes.push(node);
    }
    let leader = &nodes[0];
    let learner = &nodes[1];
    leader
        .initialize([(1, BasicNode::new("A"))].into())
        .await
        .unwrap();
    retry(async || leader.record_entry_format().await).await;
    retry(async || leader.add_learner(2, "B").await).await;
    retry(async || learner.record_entry_format().await).await;
    assert_eq!(leader.read(|s| s.entry_format_of(2)).await, 4);
    assert!(
        learner
            .watch_from_peer(1, "A", 0)
            .await
            .unwrap()
            .state
            .is_some()
    );
    let before = leader.read(Clone::clone).await;
    for cmd in [
        Command::SetHome {
            machine: "B".into(),
        },
        Command::DesiredSet {
            key: entry_format_key(1),
            spec_json: "4".into(),
            expected: None,
        },
        Command::DesiredSet {
            key: "control/auto-membership".into(),
            spec_json: "{}".into(),
            expected: None,
        },
        Command::PoolMainClaim {
            machine: "A".into(),
            node: 2,
            bot_id: "goat".into(),
        },
        Command::PoolBrainAcquire {
            machine: "A".into(),
            node: 1,
            ttl_ms: 1000,
            wall_ms: leader.now_ms(),
            waited_ms: 0,
        },
        Command::LeaseAcquire {
            key: "bot".into(),
            holder: "A".into(),
            ttl_ms: 1000,
        },
        HubCommand::Reserve {
            generation: 1,
            machine: "X".into(),
            candidate: 3,
        }
        .into(),
    ] {
        let response = leader
            .handle(RaftRequest {
                lineage: lineage.clone(),
                rpc: RaftRpc::ControlPropose {
                    from: 2,
                    origin: lineage.clone(),
                    cmd,
                },
            })
            .await;
        assert!(matches!(
            response,
            RaftResponse::Reply(RaftReply::ControlPropose(
                ControlProposeReply::Rejected { .. }
            ))
        ));
    }
    let vote = openraft::Vote::new(999, 2);
    let request = openraft::raft::VoteRequest::new(vote, None);
    for rpc in [
        RaftRpc::Vote(request.clone()),
        RaftRpc::PreVote(request),
        RaftRpc::TransferLeader(openraft::raft::TransferLeaderRequest::new(vote, 1, None)),
        RaftRpc::Snapshot {
            vote,
            meta: Default::default(),
            data: vec![],
        },
        RaftRpc::SnapshotChunk {
            vote,
            meta: Default::default(),
            transfer_id: 1,
            chunk_index: 0,
            total_chunks: 1,
            total_bytes: 1,
            data: vec![0],
        },
        RaftRpc::Append(openraft::raft::AppendEntriesRequest {
            vote,
            prev_log_id: None,
            entries: vec![],
            leader_commit: None,
        }),
    ] {
        assert!(matches!(
            leader
                .handle(RaftRequest {
                    lineage: lineage.clone(),
                    rpc
                })
                .await,
            RaftResponse::Unauthorized
        ));
    }
    assert_eq!(leader.read(Clone::clone).await, before);
    assert_ne!(leader.raft().metrics().borrow_watched().current_term, 999);
    // A receiving desktop must be able to check the authenticated sender's
    // current fence at quorum. It cannot acquire or renew that fence.
    for cmd in [
        Command::SetHome {
            machine: "A".into(),
        },
        Command::PoolMainClaim {
            machine: "A".into(),
            bot_id: "goat".into(),
            node: 1,
        },
        HubCommand::Initialize {
            owner: "A".into(),
            node: 1,
            roster: [("A/goat".into(), "goat".into())].into(),
        }
        .into(),
    ] {
        leader.propose(cmd).await.unwrap();
    }
    let Response::PoolBrain {
        lease,
        granted: true,
    } = leader
        .propose(Command::PoolBrainAcquire {
            machine: "A".into(),
            node: 1,
            ttl_ms: 15_000,
            wall_ms: leader.now_ms(),
            waited_ms: 0,
        })
        .await
        .unwrap()
        .1
    else {
        panic!("missing owner lease")
    };
    assert!(
        learner
            .check_brain_fence("A", lease.fence, 0)
            .await
            .unwrap()
            .live
    );
    assert!(
        !learner
            .check_brain_fence("A", lease.fence + 1, 0)
            .await
            .unwrap()
            .live
    );
    assert_eq!(
        leader.read(|s| s.pool.brain_lease.clone()).await,
        Some(lease)
    );
    cluster.nodes.lock().unwrap().clear();
    for n in nodes {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn auto_record_prevalidates_snapshot_lineage_before_raft() {
    use crate::{ControlAccess, RaftReply, RaftRpc, SnapshotChunkReply};
    let lineage = LineageId {
        n: 1,
        id: "00367b68-60ef-4499-831b-c9af71b92617".into(),
    };
    let mut cfg = NodeConfig::voter(2, lineage.clone(), ControlTimings::direct());
    cfg.authorizer = Some(Arc::new(|from, access| {
        from == 1 && access == ControlAccess::BootstrapReplication
    }));
    let node = ControlNode::start(
        cfg,
        Arc::new(InMemCluster::default()),
        MemLogStore::default(),
        StateMachineStore::default(),
        crate::node::system_clock(),
    )
    .await
    .unwrap();
    let vote = openraft::Vote::new_committed(999, 1);
    let data = crate::state::encode_snapshot(&crate::ControlState::default());
    let reply = node
        .handle(RaftRequest {
            lineage: lineage.clone(),
            rpc: RaftRpc::SnapshotChunk {
                vote,
                meta: Default::default(),
                transfer_id: 1,
                chunk_index: 0,
                total_chunks: 1,
                total_bytes: data.len() as u64,
                data,
            },
        })
        .await;
    assert!(matches!(
        reply,
        RaftResponse::Reply(RaftReply::SnapshotChunk(Ok(
            SnapshotChunkReply::Rejected { .. }
        )))
    ));
    assert_eq!(node.read(|s| s.lineage.clone()).await, lineage);
    assert_ne!(node.raft().metrics().borrow_watched().current_term, 999);
    node.shutdown().await;
}

#[tokio::test]
async fn manual_removal_only_drops_a_non_voter() {
    let (cluster, nodes, old) = record_with_an_old_learner().await;
    let leader = leader_of(&nodes).await;
    for voter in &nodes {
        assert!(leader.remove_learner(voter.id()).await.is_err());
    }
    assert!(leader.remove_learner(old.id()).await.unwrap());
    assert!(!leader.remove_learner(old.id()).await.unwrap());
    assert!(leader.metrics_view().learners.is_empty());
    assert_eq!(leader.metrics_view().voters.len(), 3);
    cluster.nodes.lock().unwrap().clear();
    for n in nodes.into_iter().chain([old]) {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn manual_6212_refuses_joint_learner_removal() {
    let (cluster, nodes, old) = record_with_an_old_learner().await;
    let leader = leader_of(&nodes).await;
    let sets = vec![BTreeSet::from([1, 2, 3]), BTreeSet::from([leader.id()])];
    let members = (1..=4)
        .map(|id| (id, BasicNode::new(format!("m{id}"))))
        .collect::<BTreeMap<_, _>>();
    let joint = openraft::Membership::new(sets.clone(), members).unwrap();
    leader
        .raft()
        .append_membership(joint, openraft::EntryPayload::Blank, [])
        .await
        .unwrap();
    assert!(
        leader.remove_learner(old.id()).await.is_err(),
        "flattened joint configuration"
    );
    assert_eq!(
        leader
            .raft()
            .metrics()
            .borrow_watched()
            .membership_config
            .membership()
            .get_joint_config(),
        &sets
    );
    cluster.nodes.lock().unwrap().clear();
    for n in nodes.into_iter().chain([old]) {
        n.shutdown().await;
    }
}
