use goat2_contracts::{MemoryHlc, MemoryOpKind, MemorySnapshotFile, MemorySyncFrame, MemorySyncOp};

use super::*;

fn vec_of(entries: &[(&str, u64)]) -> MemoryVersionVector {
    let mut v = MemoryVersionVector::default();
    for &(origin, seq) in entries {
        v.advance(origin, seq);
    }
    v
}

fn make_op(origin: &str, seq: u64, body: Option<&str>) -> MemorySyncOp {
    MemorySyncOp {
        op_id: format!("{origin}:{seq}"),
        origin: origin.to_owned(),
        seq,
        hlc: MemoryHlc {
            ms: 1_733_000_000_000 + seq,
            c: 0,
        },
        path: format!("notes/{origin}-{seq}.md"),
        kind: MemoryOpKind::Put,
        content_sha256: None,
        body: body.map(ToOwned::to_owned),
        forget_target: None,
        base_hlc: None,
        base_origin: None,
    }
}

fn make_snapshot_file(path: &str, origin: &str, content: &str) -> MemorySnapshotFile {
    MemorySnapshotFile {
        path: path.to_owned(),
        hlc: MemoryHlc {
            ms: 1_733_000_000_000,
            c: 0,
        },
        origin: origin.to_owned(),
        revision: "rev-1".to_owned(),
        content: content.to_owned(),
    }
}

fn extract_frames(actions: Vec<SyncAction>) -> Vec<MemorySyncFrame> {
    actions
        .into_iter()
        .filter_map(|a| match a {
            SyncAction::SendFrame(frame) => Some(frame),
            _ => None,
        })
        .collect()
}

fn handshake_streaming(
    a_vec: MemoryVersionVector,
    b_vec: MemoryVersionVector,
) -> (MemorySyncSession, MemorySyncSession) {
    let mut a = MemorySyncSession::new("dev-a", SyncRole::Initiator);
    let mut b = MemorySyncSession::new("dev-b", SyncRole::Responder);

    let a_hello = extract_frames(a.start(a_vec, MemoryVersionVector::default(), false));
    let b_hello = extract_frames(b.start(b_vec, MemoryVersionVector::default(), false));
    assert_eq!(a_hello.len(), 1);
    assert_eq!(b_hello.len(), 1);
    assert_eq!(a.phase(), SyncPhase::Hello);
    assert_eq!(b.phase(), SyncPhase::Hello);

    let a_actions = a.on_frame(b_hello.into_iter().next().unwrap());
    let b_actions = b.on_frame(a_hello.into_iter().next().unwrap());

    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(b.phase(), SyncPhase::Streaming);
    assert!(
        a_actions
            .iter()
            .any(|x| matches!(x, SyncAction::PeerAcked { .. }))
    );
    assert!(
        a_actions
            .iter()
            .any(|x| matches!(x, SyncAction::NeedNextOpsBatch { .. }))
    );
    assert!(
        b_actions
            .iter()
            .any(|x| matches!(x, SyncAction::PeerAcked { .. }))
    );
    assert!(
        b_actions
            .iter()
            .any(|x| matches!(x, SyncAction::NeedNextOpsBatch { .. }))
    );
    (a, b)
}

#[test]
fn protocol_constants_match_spec() {
    assert_eq!(MESH_CAP_MEMORY_SYNC, "memory_sync/1");
    assert_eq!(MEMORY_SYNC_PROTOCOL_VERSION, 1);
    assert_eq!(MAX_OPS_PER_BATCH, 256);
    assert_eq!(MAX_BATCH_BYTES, 2 * 1024 * 1024);
    assert_eq!(MAX_SNAPSHOT_CHUNKS, 2048);
}

#[test]
fn happy_path_idle_hello_streaming_await_ack_streaming() {
    let mut a = MemorySyncSession::new("dev-a", SyncRole::Initiator);
    let mut b = MemorySyncSession::new("dev-b", SyncRole::Responder);

    assert_eq!(a.phase(), SyncPhase::Idle);
    assert_eq!(b.phase(), SyncPhase::Idle);
    assert_eq!(a.role(), SyncRole::Initiator);
    assert_eq!(b.role(), SyncRole::Responder);
    assert_eq!(a.peer_device_id(), None);
    assert_eq!(a.peer_vector(), None);

    let a_start = a.start(
        vec_of(&[("dev-a", 2)]),
        MemoryVersionVector::default(),
        false,
    );
    assert_eq!(a.phase(), SyncPhase::Hello);
    // start() is idempotent once started.
    assert!(
        a.start(
            vec_of(&[("dev-a", 99)]),
            MemoryVersionVector::default(),
            false
        )
        .is_empty()
    );

    let b_start = b.start(
        vec_of(&[("dev-b", 1)]),
        MemoryVersionVector::default(),
        false,
    );
    assert_eq!(b.phase(), SyncPhase::Hello);

    let a_hello = extract_frames(a_start).pop().unwrap();
    let b_hello = extract_frames(b_start).pop().unwrap();

    let a_post_hello = a.on_frame(b_hello);
    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(a.peer_device_id(), Some("dev-b"));
    assert_eq!(a.peer_vector(), Some(&vec_of(&[("dev-b", 1)])));
    assert_eq!(
        a_post_hello,
        vec![
            SyncAction::PeerAcked {
                peer_device_id: "dev-b".into(),
                vector: vec_of(&[("dev-b", 1)]),
            },
            SyncAction::NeedNextOpsBatch {
                peer_device_id: "dev-b".into(),
                peer_vector: vec_of(&[("dev-b", 1)]),
            },
        ]
    );

    let _b_post_hello = b.on_frame(a_hello);
    assert_eq!(b.phase(), SyncPhase::Streaming);
    assert_eq!(b.peer_device_id(), Some("dev-a"));

    // First batch with has_more = true transitions A to AwaitAck.
    let op1 = make_op("dev-a", 1, Some("hello 1"));
    let send1 = a.send_ops_batch("batch-1".into(), vec![op1.clone()], true);
    assert_eq!(a.phase(), SyncPhase::AwaitAck);
    let ops_frame1 = extract_frames(send1).pop().unwrap();

    // B receives Ops -> ApplyOps (stays in Streaming).
    let b_apply1 = b.on_frame(ops_frame1);
    assert_eq!(b.phase(), SyncPhase::Streaming);
    assert_eq!(
        b_apply1,
        vec![SyncAction::ApplyOps {
            batch_id: "batch-1".into(),
            ops: vec![op1],
            has_more: true,
        }]
    );

    // B applies ops and emits Ack.
    let ack1_frame =
        extract_frames(b.ops_applied("batch-1".into(), vec_of(&[("dev-a", 1), ("dev-b", 1)])))
            .pop()
            .unwrap();

    // A receives Ack -> Streaming + PeerAcked + NeedNextOpsBatch (because has_more was true).
    let a_ack1 = a.on_frame(ack1_frame);
    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(
        a.peer_vector(),
        Some(&vec_of(&[("dev-a", 1), ("dev-b", 1)]))
    );
    assert_eq!(
        a_ack1,
        vec![
            SyncAction::PeerAcked {
                peer_device_id: "dev-b".into(),
                vector: vec_of(&[("dev-a", 1), ("dev-b", 1)]),
            },
            SyncAction::NeedNextOpsBatch {
                peer_device_id: "dev-b".into(),
                peer_vector: vec_of(&[("dev-a", 1), ("dev-b", 1)]),
            },
        ]
    );

    // Second batch with has_more = false -> after Ack, emits CaughtUp.
    let op2 = make_op("dev-a", 2, Some("hello 2"));
    let ops_frame2 = extract_frames(a.send_ops_batch("batch-2".into(), vec![op2], false))
        .pop()
        .unwrap();
    assert_eq!(a.phase(), SyncPhase::AwaitAck);

    let _ = b.on_frame(ops_frame2);
    let ack2_frame =
        extract_frames(b.ops_applied("batch-2".into(), vec_of(&[("dev-a", 2), ("dev-b", 1)])))
            .pop()
            .unwrap();

    let a_ack2 = a.on_frame(ack2_frame);
    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(
        a_ack2,
        vec![
            SyncAction::PeerAcked {
                peer_device_id: "dev-b".into(),
                vector: vec_of(&[("dev-a", 2), ("dev-b", 1)]),
            },
            SyncAction::CaughtUp {
                peer_device_id: "dev-b".into(),
            },
        ]
    );

    // Sending an empty final batch keeps session in Streaming and emits CaughtUp.
    let empty_res = a.send_ops_batch("empty".into(), Vec::new(), false);
    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(
        empty_res,
        vec![SyncAction::CaughtUp {
            peer_device_id: "dev-b".into(),
        }]
    );
}

#[test]
fn responder_can_receive_hello_before_local_start() {
    let mut initiator = MemorySyncSession::new("dev-a", SyncRole::Initiator);
    let mut responder = MemorySyncSession::new("dev-b", SyncRole::Responder);

    let init_hello = extract_frames(initiator.start(
        vec_of(&[("dev-a", 3)]),
        MemoryVersionVector::default(),
        false,
    ))
    .pop()
    .unwrap();

    // Responder receives peer Hello before calling start().
    let pre_start_actions = responder.on_frame(init_hello);
    assert!(pre_start_actions.is_empty());
    assert_eq!(responder.phase(), SyncPhase::Idle);

    // Calling start() emits responder Hello AND immediately completes handshake into Streaming.
    let start_actions = responder.start(
        vec_of(&[("dev-b", 1)]),
        MemoryVersionVector::default(),
        false,
    );
    assert_eq!(responder.phase(), SyncPhase::Streaming);
    assert_eq!(responder.peer_device_id(), Some("dev-a"));
    assert!(matches!(
        start_actions.first(),
        Some(SyncAction::SendFrame(MemorySyncFrame::Hello { .. }))
    ));
    assert!(start_actions
        .iter()
        .any(|a| matches!(a, SyncAction::NeedNextOpsBatch { peer_device_id, .. } if peer_device_id == "dev-a")));
}

#[test]
fn bidirectional_simultaneous_ops_exchange_while_both_in_await_ack() {
    let (mut a, mut b) = handshake_streaming(vec_of(&[("dev-a", 1)]), vec_of(&[("dev-b", 1)]));

    let op_a = make_op("dev-a", 1, Some("from A"));
    let op_b = make_op("dev-b", 1, Some("from B"));

    let frame_a = extract_frames(a.send_ops_batch("a-1".into(), vec![op_a.clone()], false))
        .pop()
        .unwrap();
    let frame_b = extract_frames(b.send_ops_batch("b-1".into(), vec![op_b.clone()], false))
        .pop()
        .unwrap();

    // Both peers are simultaneously in AwaitAck.
    assert_eq!(a.phase(), SyncPhase::AwaitAck);
    assert_eq!(b.phase(), SyncPhase::AwaitAck);

    // Each peer receives the other's Ops while still in AwaitAck.
    let a_apply = a.on_frame(frame_b);
    let b_apply = b.on_frame(frame_a);
    assert_eq!(a.phase(), SyncPhase::AwaitAck);
    assert_eq!(b.phase(), SyncPhase::AwaitAck);
    assert_eq!(
        a_apply,
        vec![SyncAction::ApplyOps {
            batch_id: "b-1".into(),
            ops: vec![op_b],
            has_more: false,
        }]
    );
    assert_eq!(
        b_apply,
        vec![SyncAction::ApplyOps {
            batch_id: "a-1".into(),
            ops: vec![op_a],
            has_more: false,
        }]
    );

    // Both apply and ack each other's batches while still awaiting ack of their own outbound batch.
    let ack_from_a =
        extract_frames(a.ops_applied("b-1".into(), vec_of(&[("dev-a", 1), ("dev-b", 1)])))
            .pop()
            .unwrap();
    let ack_from_b =
        extract_frames(b.ops_applied("a-1".into(), vec_of(&[("dev-a", 1), ("dev-b", 1)])))
            .pop()
            .unwrap();

    assert_eq!(a.phase(), SyncPhase::AwaitAck);
    assert_eq!(b.phase(), SyncPhase::AwaitAck);

    // Deliver Acks to both sides -> both settle back into Streaming + CaughtUp.
    let a_done = a.on_frame(ack_from_b);
    let b_done = b.on_frame(ack_from_a);
    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(b.phase(), SyncPhase::Streaming);
    assert!(a_done.iter().any(
        |x| matches!(x, SyncAction::CaughtUp { peer_device_id } if peer_device_id == "dev-b")
    ));
    assert!(b_done.iter().any(
        |x| matches!(x, SyncAction::CaughtUp { peer_device_id } if peer_device_id == "dev-a")
    ));
}

#[test]
fn local_write_during_await_ack_triggers_followup_batch_after_ack() {
    let (mut a, mut b) =
        handshake_streaming(vec_of(&[("dev-a", 1)]), MemoryVersionVector::default());

    // In Streaming, notify_local_write emits NeedNextOpsBatch immediately.
    let immediate = a.notify_local_write();
    assert_eq!(
        immediate,
        vec![SyncAction::NeedNextOpsBatch {
            peer_device_id: "dev-b".into(),
            peer_vector: MemoryVersionVector::default(),
        }]
    );

    // Send final batch (has_more = false) -> AwaitAck.
    let ops_frame = extract_frames(a.send_ops_batch(
        "b-1".into(),
        vec![make_op("dev-a", 1, Some("v1"))],
        false,
    ))
    .pop()
    .unwrap();
    assert_eq!(a.phase(), SyncPhase::AwaitAck);

    // Local write occurs while batch is in flight -> silent now, remembered for Ack.
    assert!(a.notify_local_write().is_empty());

    let _ = b.on_frame(ops_frame);
    let ack_frame = extract_frames(b.ops_applied("b-1".into(), vec_of(&[("dev-a", 1)])))
        .pop()
        .unwrap();

    // When Ack arrives, even though has_more was false, dirty_while_in_flight emits NeedNextOpsBatch!
    let a_after_ack = a.on_frame(ack_frame);
    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(
        a_after_ack,
        vec![
            SyncAction::PeerAcked {
                peer_device_id: "dev-b".into(),
                vector: vec_of(&[("dev-a", 1)]),
            },
            SyncAction::NeedNextOpsBatch {
                peer_device_id: "dev-b".into(),
                peer_vector: vec_of(&[("dev-a", 1)]),
            },
        ]
    );
}

#[test]
fn snapshot_negotiation_when_peer_behind_floor_vector() {
    let mut a = MemorySyncSession::new("dev-a", SyncRole::Initiator);
    let mut b = MemorySyncSession::new("dev-b", SyncRole::Responder);

    // A has compacted ops 1..=50 (floor = {dev-a: 50}, vector = {dev-a: 100}).
    // B is behind at {dev-a: 10}.
    let a_hello =
        extract_frames(a.start(vec_of(&[("dev-a", 100)]), vec_of(&[("dev-a", 50)]), false))
            .pop()
            .unwrap();
    let b_hello = extract_frames(b.start(
        vec_of(&[("dev-a", 10)]),
        MemoryVersionVector::default(),
        false,
    ))
    .pop()
    .unwrap();

    // A sees B is behind A's floor -> Snapshot + NeedSnapshot.
    let a_actions = a.on_frame(b_hello);
    assert_eq!(a.phase(), SyncPhase::Snapshot);
    assert_eq!(
        a_actions,
        vec![SyncAction::NeedSnapshot {
            peer_device_id: "dev-b".into(),
            since_vector: vec_of(&[("dev-a", 10)]),
        }]
    );

    // B sees B is behind A's floor -> Snapshot + SendFrame(SnapshotRequest).
    let b_actions = b.on_frame(a_hello);
    assert_eq!(b.phase(), SyncPhase::Snapshot);
    assert_eq!(
        b_actions,
        vec![SyncAction::SendFrame(MemorySyncFrame::SnapshotRequest {
            since_vector: vec_of(&[("dev-a", 10)]),
        })]
    );

    // A sends a 2-chunk snapshot to B.
    let snap_vec = vec_of(&[("dev-a", 100)]);
    let chunk0 = extract_frames(a.send_snapshot_chunk(
        "snap-1".into(),
        0,
        2,
        vec![make_snapshot_file("notes/a.md", "dev-a", "alpha")],
        vec!["tomb-1".into()],
        snap_vec.clone(),
    ))
    .pop()
    .unwrap();
    let chunk1 = extract_frames(a.send_snapshot_chunk(
        "snap-1".into(),
        1,
        2,
        vec![make_snapshot_file("notes/b.md", "dev-a", "beta")],
        Vec::new(),
        snap_vec.clone(),
    ))
    .pop()
    .unwrap();

    // B receives chunk 0 then chunk 1.
    let b_c0 = b.on_frame(chunk0);
    assert!(matches!(
        b_c0.as_slice(),
        [SyncAction::ApplySnapshotChunk {
            snapshot_id,
            seq: 0,
            total_chunks: 2,
            ..
        }] if snapshot_id == "snap-1"
    ));

    // Trying to ack before receiving all chunks is refused.
    let premature = b.snapshot_applied("snap-1".into(), snap_vec.clone());
    assert!(matches!(
        premature.as_slice(),
        [SyncAction::Fail { code, .. }] if code == "incomplete_snapshot"
    ));
    assert_eq!(b.phase(), SyncPhase::Snapshot);

    let b_c1 = b.on_frame(chunk1);
    assert!(matches!(
        b_c1.as_slice(),
        [SyncAction::ApplySnapshotChunk {
            snapshot_id,
            seq: 1,
            total_chunks: 2,
            ..
        }] if snapshot_id == "snap-1"
    ));

    // B finishes applying snapshot -> transitions to Streaming and emits SnapshotAck.
    let snap_ack = extract_frames(b.snapshot_applied("snap-1".into(), snap_vec.clone()))
        .pop()
        .unwrap();
    assert_eq!(b.phase(), SyncPhase::Streaming);
    assert_eq!(b.local_vector(), &snap_vec);

    // A receives SnapshotAck -> transitions to Streaming, emits PeerAcked + NeedNextOpsBatch
    // (so any ops written during snapshot transfer catch up immediately).
    let a_done = a.on_frame(snap_ack);
    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(a.peer_vector(), Some(&snap_vec));
    assert_eq!(
        a_done,
        vec![
            SyncAction::PeerAcked {
                peer_device_id: "dev-b".into(),
                vector: snap_vec.clone(),
            },
            SyncAction::NeedNextOpsBatch {
                peer_device_id: "dev-b".into(),
                peer_vector: snap_vec,
            },
        ]
    );
}

#[test]
fn snapshot_negotiation_when_snapshot_needed_flag_is_set() {
    let mut a = MemorySyncSession::new("dev-a", SyncRole::Initiator);
    let mut b = MemorySyncSession::new("dev-b", SyncRole::Responder);

    // Both vectors are empty and floors are empty, but A explicitly sets snapshot_needed = true.
    let a_hello = extract_frames(a.start(
        MemoryVersionVector::default(),
        MemoryVersionVector::default(),
        true,
    ))
    .pop()
    .unwrap();
    let b_hello = extract_frames(b.start(
        vec_of(&[("dev-b", 5)]),
        MemoryVersionVector::default(),
        false,
    ))
    .pop()
    .unwrap();

    let a_actions = a.on_frame(b_hello);
    let b_actions = b.on_frame(a_hello);

    assert_eq!(a.phase(), SyncPhase::Snapshot);
    assert_eq!(b.phase(), SyncPhase::Snapshot);
    assert_eq!(
        a_actions,
        vec![SyncAction::SendFrame(MemorySyncFrame::SnapshotRequest {
            since_vector: MemoryVersionVector::default(),
        })]
    );
    assert_eq!(
        b_actions,
        vec![SyncAction::NeedSnapshot {
            peer_device_id: "dev-a".into(),
            since_vector: MemoryVersionVector::default(),
        }]
    );

    // Complete single-chunk snapshot.
    let snap_vec = vec_of(&[("dev-b", 5)]);
    let chunk = extract_frames(b.send_snapshot_chunk(
        "snap-flag".into(),
        0,
        1,
        vec![make_snapshot_file("notes/init.md", "dev-b", "seed")],
        Vec::new(),
        snap_vec.clone(),
    ))
    .pop()
    .unwrap();

    let _ = a.on_frame(chunk);
    let ack = extract_frames(a.snapshot_applied("snap-flag".into(), snap_vec.clone()))
        .pop()
        .unwrap();
    let b_done = b.on_frame(ack);

    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(b.phase(), SyncPhase::Streaming);
    assert!(
        b_done
            .iter()
            .any(|x| matches!(x, SyncAction::NeedNextOpsBatch { .. }))
    );
}

#[test]
fn mutual_snapshot_negotiation_waits_for_both_directions() {
    let mut a = MemorySyncSession::new("dev-a", SyncRole::Initiator);
    let mut b = MemorySyncSession::new("dev-b", SyncRole::Responder);

    let a_hello = extract_frames(a.start(vec_of(&[("dev-a", 10)]), vec_of(&[("dev-a", 5)]), true))
        .pop()
        .unwrap();
    let b_hello = extract_frames(b.start(vec_of(&[("dev-b", 10)]), vec_of(&[("dev-b", 5)]), true))
        .pop()
        .unwrap();

    let a_actions = a.on_frame(b_hello);
    assert_eq!(a.phase(), SyncPhase::Snapshot);
    assert_eq!(a_actions.len(), 2);
    assert!(matches!(
        a_actions[0],
        SyncAction::SendFrame(MemorySyncFrame::SnapshotRequest { .. })
    ));
    assert!(matches!(a_actions[1], SyncAction::NeedSnapshot { .. }));

    let _ = b.on_frame(a_hello);
    assert_eq!(b.phase(), SyncPhase::Snapshot);

    // Both send their single-chunk snapshots.
    let chunk_a = extract_frames(a.send_snapshot_chunk(
        "snap-a".into(),
        0,
        1,
        Vec::new(),
        Vec::new(),
        vec_of(&[("dev-a", 10)]),
    ))
    .pop()
    .unwrap();
    let chunk_b = extract_frames(b.send_snapshot_chunk(
        "snap-b".into(),
        0,
        1,
        Vec::new(),
        Vec::new(),
        vec_of(&[("dev-b", 10)]),
    ))
    .pop()
    .unwrap();

    let _ = b.on_frame(chunk_a);
    let _ = a.on_frame(chunk_b);

    // B applies A's snapshot while B's outbound snapshot is still unacked -> stays in Snapshot.
    let merged = vec_of(&[("dev-a", 10), ("dev-b", 10)]);
    let ack_from_b = extract_frames(b.snapshot_applied("snap-a".into(), merged.clone()))
        .pop()
        .unwrap();
    assert_eq!(b.phase(), SyncPhase::Snapshot);

    // A receives B's SnapshotAck while A hasn't applied B's snapshot yet -> stays in Snapshot.
    let a_got_ack = a.on_frame(ack_from_b);
    assert_eq!(a.phase(), SyncPhase::Snapshot);
    assert!(
        a_got_ack
            .iter()
            .any(|x| matches!(x, SyncAction::PeerAcked { .. }))
    );

    // Now A finishes applying B's snapshot -> A enters Streaming and sends SnapshotAck.
    let ack_from_a = extract_frames(a.snapshot_applied("snap-b".into(), merged.clone()))
        .pop()
        .unwrap();
    assert_eq!(a.phase(), SyncPhase::Streaming);

    // B receives A's SnapshotAck -> B enters Streaming and emits PeerAcked + NeedNextOpsBatch.
    let b_got_ack = b.on_frame(ack_from_a);
    assert_eq!(b.phase(), SyncPhase::Streaming);
    assert!(
        b_got_ack
            .iter()
            .any(|x| matches!(x, SyncAction::PeerAcked { .. }))
    );
    assert!(
        b_got_ack
            .iter()
            .any(|x| matches!(x, SyncAction::NeedNextOpsBatch { .. }))
    );
}

#[test]
fn mid_stream_snapshot_request_switches_to_snapshot_phase() {
    let (mut a, _b) = handshake_streaming(vec_of(&[("dev-a", 10)]), vec_of(&[("dev-b", 2)]));
    let actions = a.on_frame(MemorySyncFrame::SnapshotRequest {
        since_vector: vec_of(&[("dev-b", 2)]),
    });
    assert_eq!(a.phase(), SyncPhase::Snapshot);
    assert_eq!(
        actions,
        vec![SyncAction::NeedSnapshot {
            peer_device_id: "dev-b".into(),
            since_vector: vec_of(&[("dev-b", 2)]),
        }]
    );
}

#[test]
fn self_device_id_and_empty_device_id_refused() {
    for bad_id in ["dev-a", "", "   "] {
        let mut a = MemorySyncSession::new("dev-a", SyncRole::Initiator);
        let _ = a.start(
            MemoryVersionVector::default(),
            MemoryVersionVector::default(),
            false,
        );
        let actions = a.on_frame(MemorySyncFrame::Hello {
            protocol_version: MEMORY_SYNC_PROTOCOL_VERSION,
            device_id: bad_id.into(),
            vector: MemoryVersionVector::default(),
            floor_vector: MemoryVersionVector::default(),
            snapshot_needed: false,
        });
        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            SyncAction::SendFrame(MemorySyncFrame::SyncError { code, .. }) if code == "invalid_peer"
        ));
        assert!(matches!(
            &actions[1],
            SyncAction::Fail { code, .. } if code == "invalid_peer"
        ));
        assert_eq!(a.peer_device_id(), None);
    }
}

#[test]
fn unsupported_protocol_version_refused() {
    let mut a = MemorySyncSession::new("dev-a", SyncRole::Initiator);
    let _ = a.start(
        MemoryVersionVector::default(),
        MemoryVersionVector::default(),
        false,
    );
    let actions = a.on_frame(MemorySyncFrame::Hello {
        protocol_version: 99,
        device_id: "dev-b".into(),
        vector: MemoryVersionVector::default(),
        floor_vector: MemoryVersionVector::default(),
        snapshot_needed: false,
    });
    assert_eq!(actions.len(), 2);
    assert!(matches!(
        &actions[0],
        SyncAction::SendFrame(MemorySyncFrame::SyncError { code, .. }) if code == "unsupported_protocol"
    ));
    assert!(matches!(
        &actions[1],
        SyncAction::Fail { code, .. } if code == "unsupported_protocol"
    ));
}

#[test]
fn mismatched_or_unexpected_ack_refused() {
    let (mut a, _b) = handshake_streaming(vec_of(&[("dev-a", 1)]), MemoryVersionVector::default());

    // Ack in Streaming (no in-flight batch) is refused.
    let stray = a.on_frame(MemorySyncFrame::Ack {
        batch_id: "b-0".into(),
        vector: MemoryVersionVector::default(),
    });
    assert!(matches!(
        stray.as_slice(),
        [
            SyncAction::SendFrame(MemorySyncFrame::SyncError { code: c1, .. }),
            SyncAction::Fail { code: c2, .. }
        ] if c1 == "unexpected_ack" && c2 == "unexpected_ack"
    ));

    // Send a batch -> AwaitAck, then deliver mismatched batch_id.
    let _ = a.send_ops_batch(
        "batch-real".into(),
        vec![make_op("dev-a", 1, Some("x"))],
        false,
    );
    assert_eq!(a.phase(), SyncPhase::AwaitAck);

    let wrong = a.on_frame(MemorySyncFrame::Ack {
        batch_id: "batch-wrong".into(),
        vector: vec_of(&[("dev-a", 1)]),
    });
    assert!(matches!(
        wrong.as_slice(),
        [
            SyncAction::SendFrame(MemorySyncFrame::SyncError { code: c1, .. }),
            SyncAction::Fail { code: c2, .. }
        ] if c1 == "unexpected_ack" && c2 == "unexpected_ack"
    ));
}

#[test]
fn out_of_order_and_invalid_snapshot_chunks_refused() {
    // 1. Non-zero initial seq rejected.
    let (mut a, _b) = handshake_streaming(
        MemoryVersionVector::default(),
        MemoryVersionVector::default(),
    );
    let out_of_order = a.on_frame(MemorySyncFrame::SnapshotChunk {
        snapshot_id: "snap-1".into(),
        seq: 1,
        total_chunks: 2,
        files: Vec::new(),
        forgotten_lines: Vec::new(),
        vector: MemoryVersionVector::default(),
    });
    assert!(matches!(
        out_of_order.as_slice(),
        [
            SyncAction::SendFrame(MemorySyncFrame::SyncError { code: c1, .. }),
            SyncAction::Fail { code: c2, .. }
        ] if c1 == "out_of_order_snapshot" && c2 == "out_of_order_snapshot"
    ));

    // 2. total_chunks == 0, total_chunks > MAX_SNAPSHOT_CHUNKS, seq >= total_chunks rejected.
    for (seq, total_chunks) in [(0, 0), (0, MAX_SNAPSHOT_CHUNKS + 1), (2, 2), (5, 2)] {
        let (mut s, _) = handshake_streaming(
            MemoryVersionVector::default(),
            MemoryVersionVector::default(),
        );
        let res = s.on_frame(MemorySyncFrame::SnapshotChunk {
            snapshot_id: "snap-bad".into(),
            seq,
            total_chunks,
            files: Vec::new(),
            forgotten_lines: Vec::new(),
            vector: MemoryVersionVector::default(),
        });
        assert!(matches!(
            res.as_slice(),
            [
                SyncAction::SendFrame(MemorySyncFrame::SyncError { code: c1, .. }),
                SyncAction::Fail { code: c2, .. }
            ] if c1 == "invalid_snapshot" && c2 == "invalid_snapshot"
        ));
    }

    // 3. Duplicate / skipped seq after chunk 0 rejected.
    let (mut s, _) = handshake_streaming(
        MemoryVersionVector::default(),
        MemoryVersionVector::default(),
    );
    let ok0 = s.on_frame(MemorySyncFrame::SnapshotChunk {
        snapshot_id: "snap-2".into(),
        seq: 0,
        total_chunks: 3,
        files: Vec::new(),
        forgotten_lines: Vec::new(),
        vector: MemoryVersionVector::default(),
    });
    assert!(matches!(
        ok0.as_slice(),
        [SyncAction::ApplySnapshotChunk { seq: 0, .. }]
    ));

    let skipped = s.on_frame(MemorySyncFrame::SnapshotChunk {
        snapshot_id: "snap-2".into(),
        seq: 2,
        total_chunks: 3,
        files: Vec::new(),
        forgotten_lines: Vec::new(),
        vector: MemoryVersionVector::default(),
    });
    assert!(matches!(
        skipped.as_slice(),
        [
            SyncAction::SendFrame(MemorySyncFrame::SyncError { code: c1, .. }),
            SyncAction::Fail { code: c2, .. }
        ] if c1 == "out_of_order_snapshot" && c2 == "out_of_order_snapshot"
    ));

    // 4. Mismatched snapshot_id mid-transfer rejected.
    let (mut s2, _) = handshake_streaming(
        MemoryVersionVector::default(),
        MemoryVersionVector::default(),
    );
    let _ = s2.on_frame(MemorySyncFrame::SnapshotChunk {
        snapshot_id: "snap-a".into(),
        seq: 0,
        total_chunks: 2,
        files: Vec::new(),
        forgotten_lines: Vec::new(),
        vector: MemoryVersionVector::default(),
    });
    let mismatched = s2.on_frame(MemorySyncFrame::SnapshotChunk {
        snapshot_id: "snap-b".into(),
        seq: 1,
        total_chunks: 2,
        files: Vec::new(),
        forgotten_lines: Vec::new(),
        vector: MemoryVersionVector::default(),
    });
    assert!(matches!(
        mismatched.as_slice(),
        [
            SyncAction::SendFrame(MemorySyncFrame::SyncError { code: c1, .. }),
            SyncAction::Fail { code: c2, .. }
        ] if c1 == "invalid_snapshot" && c2 == "invalid_snapshot"
    ));
}

#[test]
fn oversized_ops_batch_refused_by_count_and_bytes() {
    let (mut a, _) = handshake_streaming(
        MemoryVersionVector::default(),
        MemoryVersionVector::default(),
    );

    // Too many ops (MAX_OPS_PER_BATCH + 1).
    let too_many: Vec<MemorySyncOp> = (0..=MAX_OPS_PER_BATCH)
        .map(|i| make_op("dev-b", i as u64 + 1, Some("ok")))
        .collect();
    let res_count = a.on_frame(MemorySyncFrame::Ops {
        batch_id: "too-many".into(),
        ops: too_many,
        has_more: false,
    });
    assert!(matches!(
        res_count.as_slice(),
        [
            SyncAction::SendFrame(MemorySyncFrame::SyncError { code: c1, .. }),
            SyncAction::Fail { code: c2, .. }
        ] if c1 == "batch_too_large" && c2 == "batch_too_large"
    ));

    // Exact MAX_BATCH_BYTES body is accepted.
    let exact_body = "x".repeat(MAX_BATCH_BYTES);
    let res_exact = a.on_frame(MemorySyncFrame::Ops {
        batch_id: "exact-bytes".into(),
        ops: vec![make_op("dev-b", 1, Some(&exact_body))],
        has_more: false,
    });
    assert!(matches!(
        res_exact.as_slice(),
        [SyncAction::ApplyOps { batch_id, .. }] if batch_id == "exact-bytes"
    ));

    // MAX_BATCH_BYTES + 1 body is rejected.
    let over_body = "x".repeat(MAX_BATCH_BYTES + 1);
    let res_over = a.on_frame(MemorySyncFrame::Ops {
        batch_id: "over-bytes".into(),
        ops: vec![make_op("dev-b", 2, Some(&over_body))],
        has_more: false,
    });
    assert!(matches!(
        res_over.as_slice(),
        [
            SyncAction::SendFrame(MemorySyncFrame::SyncError { code: c1, .. }),
            SyncAction::Fail { code: c2, .. }
        ] if c1 == "batch_too_large" && c2 == "batch_too_large"
    ));

    // Empty batch_id is rejected.
    let res_empty_id = a.on_frame(MemorySyncFrame::Ops {
        batch_id: "   ".into(),
        ops: vec![make_op("dev-b", 3, Some("ok"))],
        has_more: false,
    });
    assert!(matches!(
        res_empty_id.as_slice(),
        [
            SyncAction::SendFrame(MemorySyncFrame::SyncError { code: c1, .. }),
            SyncAction::Fail { code: c2, .. }
        ] if c1 == "invalid_batch" && c2 == "invalid_batch"
    ));
}

#[test]
fn sync_error_clears_in_flight_and_emits_fail() {
    let (mut a, _b) = handshake_streaming(vec_of(&[("dev-a", 1)]), MemoryVersionVector::default());
    let _ = a.send_ops_batch("b-1".into(), vec![make_op("dev-a", 1, Some("hi"))], false);
    assert_eq!(a.phase(), SyncPhase::AwaitAck);

    let err_actions = a.on_frame(MemorySyncFrame::SyncError {
        code: "storage_full".into(),
        message: "peer disk full".into(),
    });
    assert_eq!(
        err_actions,
        vec![SyncAction::Fail {
            code: "storage_full".into(),
            message: "peer disk full".into(),
        }]
    );
    // In-flight state cleared cleanly back to Streaming (no dangling AwaitAck).
    assert_eq!(a.phase(), SyncPhase::Streaming);
}

#[test]
fn reset_returns_cleanly_to_idle_and_allows_rehandshake() {
    let (mut a, mut b) = handshake_streaming(vec_of(&[("dev-a", 5)]), vec_of(&[("dev-b", 3)]));

    // Put A into AwaitAck with dirty_while_in_flight set, then simulate disconnect + reset.
    let _ = a.send_ops_batch("b-1".into(), vec![make_op("dev-a", 5, Some("hi"))], true);
    let _ = a.notify_local_write();
    assert_eq!(a.phase(), SyncPhase::AwaitAck);

    a.reset();
    b.reset();

    assert_eq!(a.phase(), SyncPhase::Idle);
    assert_eq!(a.peer_device_id(), None);
    assert_eq!(a.peer_vector(), None);
    assert_eq!(a.local_vector(), &MemoryVersionVector::default());
    assert_eq!(b.phase(), SyncPhase::Idle);

    // Clean re-handshake succeeds.
    let a_hello = extract_frames(a.start(
        vec_of(&[("dev-a", 6)]),
        MemoryVersionVector::default(),
        false,
    ))
    .pop()
    .unwrap();
    let b_hello = extract_frames(b.start(
        vec_of(&[("dev-b", 4)]),
        MemoryVersionVector::default(),
        false,
    ))
    .pop()
    .unwrap();

    let a_actions = a.on_frame(b_hello);
    let b_actions = b.on_frame(a_hello);
    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(b.phase(), SyncPhase::Streaming);
    assert_eq!(a.peer_device_id(), Some("dev-b"));
    assert_eq!(b.peer_device_id(), Some("dev-a"));
    assert!(
        a_actions
            .iter()
            .any(|x| matches!(x, SyncAction::NeedNextOpsBatch { .. }))
    );
    assert!(
        b_actions
            .iter()
            .any(|x| matches!(x, SyncAction::NeedNextOpsBatch { .. }))
    );
}

#[test]
fn snapshot_request_after_hello_planned_snapshot_is_deduplicated() {
    let mut a = MemorySyncSession::new("dev-a", SyncRole::Responder);
    let mut b = MemorySyncSession::new("dev-b", SyncRole::Initiator);

    let a_hello = extract_frames(a.start(vec_of(&[("dev-a", 10)]), vec_of(&[("dev-a", 5)]), false))
        .pop()
        .unwrap();
    let b_hello = extract_frames(b.start(
        vec_of(&[("dev-a", 1)]),
        MemoryVersionVector::default(),
        false,
    ))
    .pop()
    .unwrap();

    // Both sides process Hello: A plans NeedSnapshot, B emits SnapshotRequest.
    let a_actions = a.on_frame(b_hello);
    assert!(
        a_actions
            .iter()
            .any(|x| matches!(x, SyncAction::NeedSnapshot { .. }))
    );
    let b_actions = b.on_frame(a_hello);
    let b_snap_req = extract_frames(b_actions)
        .into_iter()
        .find(|f| matches!(f, MemorySyncFrame::SnapshotRequest { .. }))
        .expect("B must send SnapshotRequest");

    // A starts streaming snapshot 1, then receives B's SnapshotRequest over the wire.
    let snap_chunk = extract_frames(a.send_snapshot_chunk(
        "snap-1".into(),
        0,
        1,
        vec![make_snapshot_file("MEMORY.md", "dev-a", "hi")],
        Vec::new(),
        vec_of(&[("dev-a", 10)]),
    ))
    .pop()
    .unwrap();

    // Redundant SnapshotRequest must be deduplicated (empty actions, no second snapshot!).
    let dup_actions = a.on_frame(b_snap_req);
    assert!(
        dup_actions.is_empty(),
        "duplicate SnapshotRequest must be ignored: {dup_actions:?}"
    );

    // B applies chunk and sends SnapshotAck for snap-1 -> A accepts cleanly and transitions to Streaming!
    let b_apply = b.on_frame(snap_chunk);
    assert!(
        b_apply
            .iter()
            .any(|x| matches!(x, SyncAction::ApplySnapshotChunk { .. }))
    );
    let b_ack = extract_frames(b.snapshot_applied("snap-1".into(), vec_of(&[("dev-a", 10)])))
        .pop()
        .unwrap();
    let a_after_ack = a.on_frame(b_ack);
    assert!(
        !a_after_ack
            .iter()
            .any(|x| matches!(x, SyncAction::Fail { .. })),
        "A must accept SnapshotAck cleanly without unexpected_snapshot_ack: {a_after_ack:?}"
    );
    assert_eq!(a.phase(), SyncPhase::Streaming);
    assert_eq!(b.phase(), SyncPhase::Streaming);
}
