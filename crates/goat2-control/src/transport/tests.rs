use super::*;
use crate::state::{ControlState, encode_snapshot};
use openraft::Vote;

fn dummy_meta() -> SnapshotMetaOf<C> {
    SnapshotMetaOf::<C>::default()
}

#[test]
fn snapshot_receiver_reassembles_multi_chunk_transfer_and_cleans_up() {
    let receiver = SnapshotReceiver::new();
    let state = ControlState {
        home: Some("home".to_owned()),
        ..ControlState::default()
    };
    let encoded = encode_snapshot(&state);
    assert!(encoded.len() > 8);
    let mid = encoded.len() / 2;
    let vote = Vote::new(1, 1);
    let meta = dummy_meta();

    match receiver.push_chunk(
        vote,
        meta.clone(),
        42,
        0,
        2,
        encoded.len() as u64,
        encoded[..mid].to_vec(),
    ) {
        ChunkIngest::Accepted {
            transfer_id: 42,
            received_chunks: 1,
        } => {}
        _ => panic!("expected Accepted for chunk 0"),
    }
    assert_eq!(receiver.active_transfers(), 1);

    // Idempotent duplicate of chunk 0 is accepted without corrupting state.
    match receiver.push_chunk(
        vote,
        meta.clone(),
        42,
        0,
        2,
        encoded.len() as u64,
        encoded[..mid].to_vec(),
    ) {
        ChunkIngest::Accepted {
            transfer_id: 42,
            received_chunks: 1,
        } => {}
        _ => panic!("expected idempotent Accepted for duplicate chunk 0"),
    }

    match receiver.push_chunk(
        vote,
        meta,
        42,
        1,
        2,
        encoded.len() as u64,
        encoded[mid..].to_vec(),
    ) {
        ChunkIngest::Ready { data, .. } => {
            assert_eq!(data, encoded);
            assert_eq!(decode_snapshot(&data).expect("decode"), state);
        }
        _ => panic!("expected Ready for final chunk"),
    }
    assert_eq!(receiver.active_transfers(), 0);
}

#[test]
fn snapshot_receiver_rejects_oversized_out_of_bounds_and_conflicting_chunks() {
    let receiver = SnapshotReceiver::new();
    let vote = Vote::new(1, 1);
    let meta = dummy_meta();

    // Exceeds MAX_SNAPSHOT_COMPRESSED_BYTES
    assert!(matches!(
        receiver.push_chunk(
            vote,
            meta.clone(),
            1,
            0,
            1,
            MAX_SNAPSHOT_COMPRESSED_BYTES as u64 + 1,
            vec![1, 2, 3],
        ),
        ChunkIngest::Rejected(_)
    ));
    // Exceeds MAX_SNAPSHOT_CHUNKS
    assert!(matches!(
        receiver.push_chunk(
            vote,
            meta.clone(),
            2,
            0,
            MAX_SNAPSHOT_CHUNKS + 1,
            10,
            vec![1, 2, 3],
        ),
        ChunkIngest::Rejected(_)
    ));
    // Out-of-bounds chunk_index
    assert!(matches!(
        receiver.push_chunk(vote, meta.clone(), 3, 2, 2, 10, vec![1, 2, 3]),
        ChunkIngest::Rejected(_)
    ));
    // Oversized chunk payload
    assert!(matches!(
        receiver.push_chunk(
            vote,
            meta.clone(),
            4,
            0,
            1,
            (SNAPSHOT_CHUNK_BYTES + 1) as u64,
            vec![0u8; SNAPSHOT_CHUNK_BYTES + 1],
        ),
        ChunkIngest::Rejected(_)
    ));
    // Conflicting duplicate chunk cleans up transfer
    assert!(matches!(
        receiver.push_chunk(vote, meta.clone(), 5, 0, 2, 6, vec![1, 2, 3]),
        ChunkIngest::Accepted { .. }
    ));
    assert!(matches!(
        receiver.push_chunk(vote, meta.clone(), 5, 0, 2, 6, vec![9, 9, 9]),
        ChunkIngest::Rejected(_)
    ));
    assert_eq!(receiver.active_transfers(), 0);
}

#[test]
fn snapshot_receiver_evicts_oldest_when_concurrent_limit_reached() {
    let receiver = SnapshotReceiver::new();
    let vote = Vote::new(1, 1);
    let meta = dummy_meta();
    for tid in 1..=(MAX_CONCURRENT_SNAPSHOT_TRANSFERS as u64 + 2) {
        assert!(matches!(
            receiver.push_chunk(vote, meta.clone(), tid, 0, 2, 8, vec![1, 2, 3, 4]),
            ChunkIngest::Accepted { .. }
        ));
    }
    assert_eq!(
        receiver.active_transfers(),
        MAX_CONCURRENT_SNAPSHOT_TRANSFERS
    );
}

#[test]
fn snapshot_receiver_expires_stale_partial_transfers_and_seeds_nonzero_transfer_ids() {
    let receiver = SnapshotReceiver::new();
    let vote = Vote::new(1, 1);
    let meta = dummy_meta();
    let t0 = Instant::now();
    assert!(matches!(
        receiver.push_chunk_at(vote, meta.clone(), 10, 0, 2, 8, vec![1, 2, 3, 4], t0),
        ChunkIngest::Accepted {
            transfer_id: 10,
            received_chunks: 1
        }
    ));
    assert_eq!(receiver.active_transfers(), 1);
    // 61 seconds later, transfer 10 is expired when another chunk arrives.
    let t1 = t0 + SNAPSHOT_TRANSFER_TTL + Duration::from_secs(1);
    assert!(matches!(
        receiver.push_chunk_at(vote, meta, 11, 0, 2, 8, vec![5, 6, 7, 8], t1),
        ChunkIngest::Accepted {
            transfer_id: 11,
            received_chunks: 1
        }
    ));
    assert_eq!(receiver.active_transfers(), 1);

    let a = initial_transfer_id(1);
    let b = initial_transfer_id(1);
    assert_ne!(a, 0);
    assert_ne!(b, 0);
    assert_ne!(a, b);
}

#[tokio::test]
async fn auto_record_network_never_supersedes_on_peer_reply() {
    use openraft::network::{RPCOption, RaftNetworkFactory, v2::RaftNetworkV2};
    use std::sync::Arc;
    struct Other;
    impl ControlTransport for Other {
        async fn call(
            &self,
            _: NodeId,
            _: &str,
            request: RaftRequest,
        ) -> Result<RaftResponse, TransportError> {
            Ok(RaftResponse::OtherLineage {
                current: request.lineage.next("unsolicited"),
            })
        }
    }
    let (tx, rx) = tokio::sync::watch::channel(None);
    let lineage = LineageId {
        n: 1,
        id: "00367b68-60ef-4499-831b-c9af71b92617".into(),
    };
    let mut factory = ControlNetworkFactory::new(1, lineage, Arc::new(tx), Arc::new(Other));
    let mut client = factory.new_client(2, &openraft::BasicNode::new("B")).await;
    let vote = VoteRequest::new(openraft::Vote::new(1, 1), None);
    assert!(
        client
            .vote(vote, RPCOption::new(Duration::from_secs(1)))
            .await
            .is_err()
    );
    assert!(rx.borrow().is_none());
}

/// Replication to a peer that keeps failing backs off 200 ms, 400 ms, 800 ms, ... up to the
/// record's election minimum instead of openraft's constant 200 ms; without a cap openraft's own
/// default stays in charge (devlog 2026-12-21-host-cpu-autohub-livelock).
#[tokio::test]
async fn replication_backoff_doubles_up_to_its_cap() {
    use openraft::network::RaftNetworkFactory as _;
    use openraft::network::v2::RaftNetworkV2 as _;
    use std::sync::Arc;
    use std::time::Duration;
    struct Silent;
    impl ControlTransport for Silent {
        async fn call(
            &self,
            _target: NodeId,
            _addr: &str,
            _request: RaftRequest,
        ) -> Result<RaftResponse, TransportError> {
            Err(TransportError::Unreachable("no stream".into()))
        }
    }
    let lineage = LineageId::first();
    let superseded = Arc::new(tokio::sync::watch::channel(None).0);
    let node = openraft::BasicNode::new("B");
    let mut plain =
        ControlNetworkFactory::new(1, lineage.clone(), superseded.clone(), Arc::new(Silent));
    assert!(plain.new_client(2, &node).await.backoff().is_none());
    let mut capped = ControlNetworkFactory::new(1, lineage, superseded, Arc::new(Silent))
        .with_replication_backoff_cap(Duration::from_secs(1));
    let delays: Vec<u64> = capped
        .new_client(2, &node)
        .await
        .backoff()
        .expect("a capped factory backs off")
        .take(6)
        .map(|d| d.as_millis() as u64)
        .collect();
    assert_eq!(delays, [200, 400, 800, 1000, 1000, 1000]);
}
