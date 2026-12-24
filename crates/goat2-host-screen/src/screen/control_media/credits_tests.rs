//! Keyframe priority in the media queue, driven with real envelopes with and without the keyframe flag.
//! No producer sends delta frames today: these hold the rule for the first codec that does.

use std::sync::Arc;

use super::credits::{
    FrameKind, KEYFRAME_RESERVED_BYTES, MEDIA_CREDIT_BYTES, MediaLane, PendingMediaFrame,
};
use super::*;

fn frame(seq: u32, flags: u8) -> Vec<u8> {
    ControlMediaFrameEnvelope::media(
        ControlMediaSurface::Desktop,
        ControlMediaCodec::Jpeg,
        flags,
        seq,
        640,
        480,
        0,
        0,
        vec![7; 32],
    )
    .and_then(|envelope| envelope.encode())
    .expect("a valid frame")
}

fn key(queue: &DualMediaQueue, seq: u32) -> bool {
    queue.push_binary_frame(frame(seq, FLAG_KEYFRAME), 1, false)
}

fn delta(queue: &DualMediaQueue, seq: u32) -> bool {
    queue.push_binary_frame(frame(seq, 0), 1, false)
}

/// The sequence number of the next item, which must be a frame.
async fn next_seq(queue: &DualMediaQueue) -> u32 {
    match queue.next_item().await {
        Some(OutboundMediaItem::BinaryFrame { bytes, .. }) => {
            ControlMediaFrameEnvelope::decode(&bytes).unwrap().seq
        }
        other => panic!("expected a frame, got {other:?}"),
    }
}

fn queue() -> Arc<DualMediaQueue> {
    DualMediaQueue::new(ControlMediaSurface::Desktop)
}

#[tokio::test]
async fn a_delta_never_replaces_an_unread_keyframe() {
    let queue = queue();
    assert!(key(&queue, 1));
    assert!(delta(&queue, 2));
    assert_eq!(next_seq(&queue).await, 1);
    assert_eq!(next_seq(&queue).await, 2);
    assert_eq!(queue.dropped_frames(), 0);
}

#[tokio::test]
async fn a_delta_without_its_keyframe_is_refused() {
    let queue = queue();
    assert!(!delta(&queue, 1));
    assert!(!queue.has_pending_media());
    assert_eq!(queue.dropped_frames(), 1);
}

#[tokio::test]
async fn deltas_stop_at_their_share_and_a_keyframe_is_still_admitted() {
    let queue = queue();
    assert!(key(&queue, 1));
    // The frame being written keeps its credit.
    assert_eq!(next_seq(&queue).await, 1);
    for seq in 2..=6 {
        assert!(delta(&queue, seq), "delta {seq}");
    }
    assert!(!delta(&queue, 7), "the last two credits are the keyframes'");
    // Frame 7 is gone, so 8 cannot be decoded even once there is room.
    assert_eq!(next_seq(&queue).await, 2);
    assert!(!delta(&queue, 8));
    assert!(key(&queue, 9));
    assert_eq!(next_seq(&queue).await, 9);
    // 7 and 8 refused, 3 to 6 superseded.
    assert_eq!(queue.dropped_frames(), 6);
    assert!(delta(&queue, 10));
    assert_eq!(next_seq(&queue).await, 10);
}

#[tokio::test]
async fn a_wipe_makes_deltas_wait_for_a_keyframe() {
    let queue = queue();
    assert!(key(&queue, 1));
    assert!(delta(&queue, 2));
    queue.push_private_wipe(ControlMediaSurface::Desktop, 3, 0);
    assert!(!queue.has_pending_media());
    assert!(!delta(&queue, 4));
    assert!(key(&queue, 5));
    assert!(matches!(
        queue.next_item().await,
        Some(OutboundMediaItem::Signal(ControlSignal::PrivateWipe { .. }))
    ));
    assert_eq!(next_seq(&queue).await, 5);
}

#[tokio::test]
async fn a_refused_frame_that_carries_a_wipe_leaves_the_wipe() {
    let queue = queue();
    assert!(key(&queue, 1));
    assert!(!queue.push_binary_frame(frame(2, 0), 1, true));
    assert!(!queue.has_pending_media(), "older pixels are gone too");
    assert!(matches!(
        queue.next_item().await,
        Some(OutboundMediaItem::Signal(ControlSignal::PrivateWipe { .. }))
    ));
}

#[tokio::test]
async fn skipping_a_frame_keeps_a_newer_keyframe_and_drops_dependent_deltas() {
    // Keyframes only, as every producer sends today: the gate closed on 1 while 2 arrived.
    let queue = queue();
    assert!(key(&queue, 1));
    assert_eq!(next_seq(&queue).await, 1);
    assert!(key(&queue, 2));
    queue.note_frame_skipped();
    assert_eq!(next_seq(&queue).await, 2);
    assert_eq!(queue.dropped_frames(), 0);

    assert!(delta(&queue, 3));
    queue.note_frame_skipped();
    assert!(!queue.has_pending_media());
    assert!(!delta(&queue, 4));
    assert!(key(&queue, 5));
    assert_eq!(next_seq(&queue).await, 5);
}

fn sized(bytes: usize) -> PendingMediaFrame {
    PendingMediaFrame {
        bytes: vec![0; bytes],
        gate_generation: 1,
        queue_generation: 1,
    }
}

/// Envelopes stop at 512 KiB, so only larger synthetic frames reach the byte credits.
#[test]
fn deltas_stop_at_their_byte_share_and_the_rest_fits_a_keyframe() {
    let delta_share = MEDIA_CREDIT_BYTES - KEYFRAME_RESERVED_BYTES;
    let mut lane = MediaLane::new();
    assert!(lane.offer(FrameKind::Keyframe, sized(1000)).admitted);
    assert!(lane.take().is_some());
    assert!(
        lane.offer(FrameKind::Delta, sized(delta_share - 1000))
            .admitted,
        "the frame being written is charged, and the share is used to the byte"
    );
    assert!(!lane.offer(FrameKind::Delta, sized(1)).admitted);
    // The largest delta is being written and a keyframe of the reserved size still fits.
    lane.written();
    assert!(lane.take().is_some());
    let offer = lane.offer(FrameKind::Keyframe, sized(KEYFRAME_RESERVED_BYTES));
    assert!(offer.admitted);
    assert!(!lane.offer(FrameKind::Delta, sized(1)).admitted);
    assert!(
        !lane
            .offer(FrameKind::Keyframe, sized(MEDIA_CREDIT_BYTES))
            .admitted
    );

    lane.clear();
    lane.written();
    assert!(
        lane.offer(FrameKind::Keyframe, sized(MEDIA_CREDIT_BYTES))
            .admitted
    );
}

#[tokio::test]
async fn a_frame_that_went_stale_unread_does_not_keep_a_closed_queue_waiting() {
    let queue = queue();
    assert!(key(&queue, 1));
    queue.bump_generation_for_test();
    queue.close();
    let end = tokio::time::timeout(std::time::Duration::from_secs(5), queue.next_item()).await;
    assert_eq!(end, Ok(None));
}

#[tokio::test]
async fn a_generation_that_moved_drops_what_was_queued_under_it() {
    let queue = queue();
    assert!(key(&queue, 1));
    assert!(delta(&queue, 2));
    queue.clear_slot_atomic();
    assert!(!delta(&queue, 3));
    assert!(key(&queue, 4));
    assert_eq!(next_seq(&queue).await, 4);
    queue.close();
    assert_eq!(queue.next_item().await, None);
}
