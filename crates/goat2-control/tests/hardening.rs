//! Integration tests for control-plane hardening:
//! - Multi-chunk binary zstd snapshot streaming, corrupt-chunk rejection, and mid-stream cancellation
//! - Pre-commit entry & inline payload caps (local and forwarded, never appended to Raft log)
//! - Explicit authorization for `ControlPropose` and `ControlWatch` (unauthorized rejected;
//!   authorized non-voters and cluster members permitted)
//! - Non-voter and follower `ControlPropose` forwarding (with follower -> leader redirect)
//! - Non-voter `ControlWatch` incremental polling (unchanged -> None, changed -> decoded snapshot)
//! - Legacy `RaftRpc::Snapshot` pre-validation and proper `RaftReply::Snapshot` error variant

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_control::node::ProposeError;
use goat2_control::state::{
    Command, LineageId, MAX_ENTRY_BYTES, MAX_INLINE_PAYLOAD_BYTES, MAX_SNAPSHOT_COMPRESSED_BYTES,
    Response, SNAPSHOT_CHUNK_BYTES, encode_snapshot,
};
use goat2_control::store::{MemLogStore, StateMachineStore};
use goat2_control::transport::{
    ControlClient, ControlNetworkFactory, ControlTransport, ForwardError, RaftReply, RaftRequest,
    RaftResponse, RaftRpc, SnapshotChunkReply, TransportError, WatchError,
};
use goat2_control::types::TypeConfig;
use goat2_control::{
    ControlAccess, ControlAuthorizer, ControlNode, ControlTimings, NodeConfig, NodeId,
};
use openraft::async_runtime::WatchReceiver;
use openraft::errors::{ReplicationClosed, StreamingError};
use openraft::network::{RPCOption, RaftNetworkFactory, v2::RaftNetworkV2};
use openraft::type_config::alias::SnapshotMetaOf;
use openraft::{BasicNode, ServerState, Snapshot, Vote};
use tokio::sync::Notify;

mod support;

/// In-memory cluster router that dispatches [`RaftRequest`] directly to target [`ControlNode`]s
/// while recording RPC stats for assertions.
#[derive(Default)]
struct InMemCluster {
    nodes: Mutex<BTreeMap<NodeId, Arc<ControlNode>>>,
    chunks_seen: AtomicUsize,
    forwards_seen: AtomicUsize,
}

impl InMemCluster {
    fn register(&self, id: NodeId, node: Arc<ControlNode>) {
        self.nodes.lock().unwrap().insert(id, node);
    }

    fn node(&self, id: NodeId) -> Arc<ControlNode> {
        self.nodes.lock().unwrap()[&id].clone()
    }
}

impl ControlTransport for InMemCluster {
    async fn call(
        &self,
        target: NodeId,
        _addr: &str,
        request: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        if matches!(request.rpc, RaftRpc::SnapshotChunk { .. }) {
            self.chunks_seen.fetch_add(1, Ordering::SeqCst);
        }
        if matches!(request.rpc, RaftRpc::ControlPropose { .. }) {
            self.forwards_seen.fetch_add(1, Ordering::SeqCst);
        }
        let target_node = self
            .nodes
            .lock()
            .unwrap()
            .get(&target)
            .cloned()
            .ok_or_else(|| TransportError::Unreachable(format!("unknown node {target}")))?;
        Ok(target_node.handle(request).await)
    }
}

/// Generates pseudo-random ASCII bytes of length `len` so zstd output exceeds `SNAPSHOT_CHUNK_BYTES`.
fn incompressible_ascii(seed: u64, len: usize) -> String {
    let mut x = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let ch = b'!' + ((x % 93) as u8);
        out.push(ch as char);
    }
    out
}

async fn wait_leader(nodes: &[Arc<ControlNode>]) -> (NodeId, NodeId) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut leader = None;
        let mut all_agree = true;
        for n in nodes {
            let m = n.raft().metrics().borrow_watched().clone();
            match m.current_leader {
                Some(l) if leader.is_none_or(|prev| prev == l) => leader = Some(l),
                _ => {
                    all_agree = false;
                    break;
                }
            }
        }
        if all_agree
            && let Some(l) = leader
            && nodes
                .iter()
                .find(|n| n.id() == l)
                .is_some_and(|n| n.raft().metrics().borrow_watched().state == ServerState::Leader)
        {
            let follower = nodes.iter().find(|n| n.id() != l).unwrap().id();
            return (l, follower);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "cluster did not elect a leader in time"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn start_three_node_cluster(
    authorizer: Option<ControlAuthorizer>,
) -> (Arc<InMemCluster>, Vec<Arc<ControlNode>>) {
    let cluster = Arc::new(InMemCluster::default());
    let timings = ControlTimings {
        heartbeat_ms: 80,
        election_min_ms: 250,
        election_max_ms: 450,
    };
    let mut nodes = Vec::new();
    for id in [1u64, 2, 3] {
        let mut cfg = NodeConfig::voter(id, LineageId::first(), timings);
        cfg.authorizer = authorizer.clone();
        let node = Arc::new(
            ControlNode::start(
                cfg,
                support::Network::new(cluster.clone(), timings, module_path!()),
                MemLogStore::default(),
                StateMachineStore::default(),
                goat2_control::node::system_clock(),
            )
            .await
            .expect("start node"),
        );
        cluster.register(id, node.clone());
        nodes.push(node);
    }
    let voters = BTreeMap::from([
        (1, BasicNode::new("m1")),
        (2, BasicNode::new("m2")),
        (3, BasicNode::new("m3")),
    ]);
    nodes[0].initialize(voters).await.expect("initialize");
    (cluster, nodes)
}

#[tokio::test]
async fn pre_commit_entry_caps_authorization_and_non_voter_forward_and_watch() {
    // Explicitly authorize non-voter node 99 (and deny unknown node 999).
    let auth: ControlAuthorizer = Arc::new(|from, access| {
        from == 99 && matches!(access, ControlAccess::Propose | ControlAccess::Watch)
    });
    let (cluster, nodes) = start_three_node_cluster(Some(auth)).await;
    let (leader_id, follower_id) = wait_leader(&nodes).await;
    let leader = cluster.node(leader_id);
    let follower = cluster.node(follower_id);

    // 1. Pre-commit entry & inline payload caps reject BEFORE client_write without advancing log.
    // Wait briefly for initial TermStart to settle, then snapshot log index.
    let (base_idx, _) = leader
        .propose(Command::SetHome {
            machine: "init".into(),
        })
        .await
        .expect("init write");

    let too_big_inline = "z".repeat(MAX_INLINE_PAYLOAD_BYTES + 1);
    assert!(matches!(
        leader
            .propose(Command::PlacementResolve {
                owner_key: "owner-big".into(),
                target: "m2".into(),
                payload_json: too_big_inline.clone(),
            })
            .await,
        Err(ProposeError::EntryTooLarge {
            max_bytes: MAX_INLINE_PAYLOAD_BYTES,
            ..
        })
    ));
    assert!(matches!(
        leader
            .propose(Command::DesiredSet {
                key: "desired-big".into(),
                spec_json: too_big_inline,
                expected: None,
            })
            .await,
        Err(ProposeError::EntryTooLarge {
            max_bytes: MAX_INLINE_PAYLOAD_BYTES,
            ..
        })
    ));

    // Oversized key / owner_key (> 96 KiB MAX_ENTRY_BYTES) rejected pre-commit locally.
    let too_big_key = "k".repeat(MAX_ENTRY_BYTES + 1);
    assert!(matches!(
        leader
            .propose(Command::DesiredSet {
                key: too_big_key.clone(),
                spec_json: "{}".into(),
                expected: None,
            })
            .await,
        Err(ProposeError::EntryTooLarge {
            max_bytes: MAX_ENTRY_BYTES,
            ..
        })
    ));
    assert!(matches!(
        leader
            .propose(Command::PlacementResolve {
                owner_key: too_big_key.clone(),
                target: "m2".into(),
                payload_json: "{}".into(),
            })
            .await,
        Err(ProposeError::EntryTooLarge {
            max_bytes: MAX_ENTRY_BYTES,
            ..
        })
    ));

    // Also rejected pre-commit when forwarded via ControlPropose.
    let authorized_non_voter = ControlClient::new(99, LineageId::first(), cluster.clone());
    assert!(matches!(
        authorized_non_voter
            .propose(
                follower_id,
                &format!("m{follower_id}"),
                Command::DesiredSet {
                    key: too_big_key,
                    spec_json: "{}".into(),
                    expected: None,
                },
            )
            .await,
        Err(ForwardError::Rejected { .. })
    ));

    // Verify NONE of the rejected oversized proposals entered the Raft log!
    assert_eq!(
        leader.raft().metrics().borrow_watched().last_log_index,
        Some(base_idx),
        "rejected entries must never enter the Raft log"
    );

    // 2. Unauthorized caller (node 999) is rejected for BOTH ControlPropose and ControlWatch.
    let unauthorized = ControlClient::new(999, LineageId::first(), cluster.clone());
    assert_eq!(
        unauthorized
            .propose(
                leader_id,
                &format!("m{leader_id}"),
                Command::SetHome {
                    machine: "evil".into(),
                },
            )
            .await,
        Err(ForwardError::Rejected {
            reason: "unauthorized".to_owned(),
        })
    );
    assert_eq!(
        unauthorized
            .watch(leader_id, &format!("m{leader_id}"), 0)
            .await,
        Err(WatchError::Rejected {
            reason: "unauthorized".to_owned(),
        })
    );

    // 3. Authorized non-voter proposes via follower -> redirected to leader -> commits!
    let (idx1, r1) = authorized_non_voter
        .propose(
            follower_id,
            &format!("m{follower_id}"),
            Command::SetHome {
                machine: "m1".into(),
            },
        )
        .await
        .expect("non-voter forward via follower");
    assert_eq!(r1, Response::HomeSet);
    assert_eq!(idx1, base_idx + 1);
    assert!(cluster.forwards_seen.load(Ordering::SeqCst) >= 2);

    // 4. Follower (a Raft member, automatically authorized) commits via propose_or_forward.
    let (idx2, r2) = follower
        .propose_or_forward(Command::DesiredSet {
            key: "svc:alpha".into(),
            spec_json: r#"{"replicas":3}"#.into(),
            expected: None,
        })
        .await
        .expect("follower propose_or_forward");
    assert_eq!(r2, Response::Desired { generation: idx2 });

    // 5. Authorized non-voter ControlWatch: first poll fetches decoded state; repeat poll returns
    //    None; new write triggers a fresh snapshot update.
    let watch1 = authorized_non_voter
        .watch(leader_id, &format!("m{leader_id}"), 0)
        .await
        .expect("initial watch");
    assert!(watch1.applied_index >= idx2);
    assert_eq!(watch1.leader_id, Some(leader_id));
    let state1 = watch1.state.expect("initial state present");
    assert_eq!(state1.home.as_deref(), Some("m1"));
    assert_eq!(state1.desired["svc:alpha"].spec_json, r#"{"replicas":3}"#);

    let watch_same = authorized_non_voter
        .watch(leader_id, &format!("m{leader_id}"), watch1.applied_index)
        .await
        .expect("unchanged watch");
    assert_eq!(watch_same.applied_index, watch1.applied_index);
    assert!(
        watch_same.state.is_none(),
        "unchanged watch must not send snapshot"
    );

    let (idx3, _) = authorized_non_voter
        .propose(
            leader_id,
            &format!("m{leader_id}"),
            Command::InboxPut {
                item_id: "item-1".into(),
                kind: "alert".into(),
                machine: "m2".into(),
                thread_id: None,
            },
        )
        .await
        .expect("inbox put");
    let watch2 = authorized_non_voter
        .watch(leader_id, &format!("m{leader_id}"), watch1.applied_index)
        .await
        .expect("updated watch");
    assert!(watch2.applied_index >= idx3);
    let state2 = watch2.state.expect("updated state present");
    assert!(state2.inbox.contains_key("item-1"));

    for n in nodes {
        n.shutdown().await;
    }
}

#[tokio::test]
async fn multi_chunk_compressed_snapshot_streams_installs_and_rejects_corrupt_and_legacy_bad() {
    let (cluster, nodes) = start_three_node_cluster(None).await;
    let (leader_id, _) = wait_leader(&nodes).await;
    let leader = cluster.node(leader_id);

    // Populate incompressible desired specs (each <= 64 KiB) so the compressed snapshot spans
    // multiple 256 KiB chunks (> 512 KiB compressed -> >= 3 chunks).
    for i in 0..16u64 {
        let spec = incompressible_ascii(1000 + i, 56 * 1024);
        let (_, resp) = leader
            .propose(Command::DesiredSet {
                key: format!("blob-{i:02}"),
                spec_json: spec,
                expected: None,
            })
            .await
            .expect("propose blob");
        assert!(matches!(resp, Response::Desired { .. }));
    }

    let state_copy = leader.read(|s| s.clone()).await;
    let compressed = encode_snapshot(&state_copy);
    assert!(
        compressed.len() > SNAPSHOT_CHUNK_BYTES * 2,
        "expected multi-chunk compressed snapshot, got {} bytes",
        compressed.len()
    );

    let applied = leader
        .raft()
        .metrics()
        .borrow_watched()
        .last_applied
        .expect("applied");
    leader.raft().trigger().snapshot().await.expect("snapshot");
    leader
        .raft()
        .wait(Some(Duration::from_secs(10)))
        .metrics(
            |m| m.snapshot.is_some_and(|s| s.index() >= applied.index()),
            "snapshot built",
        )
        .await
        .expect("wait snapshot");
    leader
        .raft()
        .trigger()
        .purge_log(applied.index())
        .await
        .expect("purge");
    leader
        .raft()
        .wait(Some(Duration::from_secs(10)))
        .metrics(|m| m.purged.is_some(), "log purged")
        .await
        .expect("wait purge");

    let timings = ControlTimings {
        heartbeat_ms: 80,
        election_min_ms: 250,
        election_max_ms: 450,
    };
    let learner = Arc::new(
        ControlNode::start(
            NodeConfig::voter(4, LineageId::first(), timings),
            support::Network::new(cluster.clone(), timings, module_path!()),
            MemLogStore::default(),
            StateMachineStore::default(),
            goat2_control::node::system_clock(),
        )
        .await
        .expect("start learner"),
    );
    cluster.register(4, learner.clone());
    leader.add_learner(4, "m4").await.expect("add learner");

    learner
        .raft()
        .wait(Some(Duration::from_secs(10)))
        .metrics(
            |m| m.last_applied.is_some_and(|l| l.index() >= applied.index()),
            "learner caught up via streamed snapshot",
        )
        .await
        .expect("learner caught up");

    assert!(
        cluster.chunks_seen.load(Ordering::SeqCst) >= 3,
        "expected >= 3 streamed snapshot chunks, saw {}",
        cluster.chunks_seen.load(Ordering::SeqCst)
    );
    let learner_state = learner.read(|s| s.clone()).await;
    assert_eq!(learner_state.desired.len(), 16);
    assert_eq!(
        learner_state.desired["blob-00"],
        state_copy.desired["blob-00"]
    );

    // Learner (now a member in Raft membership) is authorized for ControlWatch without a custom
    // authorizer!
    let learner_watch = learner
        .watch_from_peer(leader_id, &format!("m{leader_id}"), 0)
        .await
        .expect("learner member is authorized to watch");
    assert!(learner_watch.state.is_some());

    // Corrupt chunked snapshot is rejected cleanly without harming learner's Raft engine.
    let corrupt_resp = learner
        .handle(RaftRequest {
            lineage: LineageId::first(),
            rpc: RaftRpc::SnapshotChunk {
                vote: Vote::new(999, leader_id),
                meta: SnapshotMetaOf::<TypeConfig>::default(),
                transfer_id: 9999,
                chunk_index: 0,
                total_chunks: 1,
                total_bytes: 12,
                data: b"not-a-valid!".to_vec(),
            },
        })
        .await;
    assert!(matches!(
        corrupt_resp,
        RaftResponse::Reply(RaftReply::SnapshotChunk(Ok(
            SnapshotChunkReply::Rejected { .. }
        )))
    ));

    // Legacy RaftRpc::Snapshot with oversized or corrupt bytes returns RaftReply::Snapshot(Err(..))
    // (proper reply variant) and keeps the receiver Raft engine healthy.
    let legacy_oversized = learner
        .handle(RaftRequest {
            lineage: LineageId::first(),
            rpc: RaftRpc::Snapshot {
                vote: Vote::new(999, leader_id),
                meta: SnapshotMetaOf::<TypeConfig>::default(),
                data: vec![0u8; MAX_SNAPSHOT_COMPRESSED_BYTES + 1],
            },
        })
        .await;
    assert!(matches!(
        legacy_oversized,
        RaftResponse::Reply(RaftReply::Snapshot(Err(_)))
    ));
    let legacy_corrupt = learner
        .handle(RaftRequest {
            lineage: LineageId::first(),
            rpc: RaftRpc::Snapshot {
                vote: Vote::new(999, leader_id),
                meta: SnapshotMetaOf::<TypeConfig>::default(),
                data: b"corrupt-legacy".to_vec(),
            },
        })
        .await;
    assert!(matches!(
        legacy_corrupt,
        RaftResponse::Reply(RaftReply::Snapshot(Err(_)))
    ));
    assert_eq!(learner.read(|s| s.desired.len()).await, 16);

    learner.shutdown().await;
    for n in nodes {
        n.shutdown().await;
    }
}

/// Transport that pauses after the first chunk so the test can fire `cancel` mid-stream.
struct CancelMidStreamTransport {
    first_chunk_arrived: Arc<Notify>,
    release_second: Arc<Notify>,
    chunks_received: Arc<AtomicUsize>,
}

impl ControlTransport for CancelMidStreamTransport {
    async fn call(
        &self,
        _target: NodeId,
        _addr: &str,
        request: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        let idx = self.chunks_received.fetch_add(1, Ordering::SeqCst);
        match request.rpc {
            RaftRpc::SnapshotChunk {
                transfer_id,
                chunk_index,
                ..
            } => {
                if idx == 0 {
                    self.first_chunk_arrived.notify_one();
                    Ok(RaftResponse::Reply(RaftReply::SnapshotChunk(Ok(
                        SnapshotChunkReply::Accepted {
                            transfer_id,
                            received_chunks: chunk_index + 1,
                        },
                    ))))
                } else {
                    self.release_second.notified().await;
                    Ok(RaftResponse::Reply(RaftReply::SnapshotChunk(Ok(
                        SnapshotChunkReply::Accepted {
                            transfer_id,
                            received_chunks: chunk_index + 1,
                        },
                    ))))
                }
            }
            other => panic!("unexpected rpc {other:?}"),
        }
    }
}

#[tokio::test]
async fn streaming_snapshot_respects_cancellation_mid_stream() {
    let first_chunk_arrived = Arc::new(Notify::new());
    let release_second = Arc::new(Notify::new());
    let chunks_received = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(CancelMidStreamTransport {
        first_chunk_arrived: first_chunk_arrived.clone(),
        release_second,
        chunks_received: chunks_received.clone(),
    });
    let (superseded_tx, _) = tokio::sync::watch::channel(None);
    let mut factory =
        ControlNetworkFactory::new(1, LineageId::first(), Arc::new(superseded_tx), transport);
    let mut net = factory.new_client(2, &BasicNode::new("m2")).await;

    let payload = vec![0x42u8; SNAPSHOT_CHUNK_BYTES * 2 + 1024];
    let snapshot = Snapshot {
        meta: SnapshotMetaOf::<TypeConfig>::default(),
        snapshot: std::io::Cursor::new(payload),
    };
    let cancel_trigger = Arc::new(Notify::new());
    let cancel_wait = cancel_trigger.clone();
    let cancel_fut = async move {
        cancel_wait.notified().await;
        ReplicationClosed::new("cancelled mid-stream")
    };

    let task = tokio::spawn(async move {
        net.full_snapshot(
            Vote::new(1, 1),
            snapshot,
            cancel_fut,
            RPCOption::new(Duration::from_secs(5)),
        )
        .await
    });

    first_chunk_arrived.notified().await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    cancel_trigger.notify_one();

    let result = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("cancelled promptly")
        .expect("join");
    assert!(matches!(result, Err(StreamingError::Closed(_))));
    assert!(
        chunks_received.load(Ordering::SeqCst) <= 2,
        "must stop sending chunks after cancellation"
    );
}
