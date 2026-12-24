use goat2_state_kernels::replay_ring::*;

fn filled(count: u64) -> ReplayRing<u64, 3> {
    let mut ring = ReplayRing::new(1, 0, 100);
    for seq in 1..=count {
        assert!(ring.push(seq, seq * 10, 10).is_ok());
    }
    ring
}

fn after(ring: &ReplayRing<u64, 3>, epoch: u64, seq: u64) -> Result<Vec<(u64, u64)>, ResetReason> {
    ring.resume(epoch, seq)
        .map(|r| r.map(|(s, v)| (s, *v)).collect())
}

#[test]
fn a_cursor_gets_every_later_event_in_order_across_wraparound() {
    let ring = filled(5);
    assert_eq!((ring.len(), ring.bytes(), ring.last_seq()), (3, 30, 5));
    assert_eq!(after(&ring, 1, 2), Ok(vec![(3, 30), (4, 40), (5, 50)]));
    assert_eq!(after(&ring, 1, 4), Ok(vec![(5, 50)]));
    assert_eq!(after(&ring, 1, 5), Ok(vec![]));
}

#[test]
fn a_cursor_the_ring_cannot_serve_gets_a_reset() {
    let ring = filled(5);
    assert_eq!(after(&ring, 1, 1), Err(ResetReason::TooFarBehind));
    assert_eq!(after(&ring, 1, 6), Err(ResetReason::InvalidCursor));
    assert_eq!(after(&ring, 2, 5), Err(ResetReason::EpochChanged));
}

#[test]
fn the_byte_cap_evicts_the_oldest_events() {
    let mut ring = filled(3);
    assert_eq!(
        ring.push(4, 40, 85),
        Ok(Pushed {
            kept: true,
            evicted: 2
        })
    );
    assert_eq!((ring.len(), ring.bytes()), (2, 95));
    assert_eq!(after(&ring, 1, 2), Ok(vec![(3, 30), (4, 40)]));
}

#[test]
fn an_event_too_large_to_keep_leaves_no_silent_gap() {
    let mut ring = filled(3);
    assert_eq!(
        ring.push(4, 40, 101),
        Ok(Pushed {
            kept: false,
            evicted: 3
        })
    );
    assert_eq!(after(&ring, 1, 3), Err(ResetReason::TooFarBehind));
    assert_eq!(after(&ring, 1, 4), Ok(vec![]));
    assert!(ring.push(5, 50, 10).is_ok());
    assert_eq!(after(&ring, 1, 4), Ok(vec![(5, 50)]));
}

#[test]
fn a_push_must_be_the_next_sequence() {
    let mut ring = filled(3);
    assert_eq!(
        ring.push(5, 50, 1),
        Err(PushRefusal::NotConsecutive { expected: 4 })
    );
    assert_eq!(
        ring.push(3, 30, 1),
        Err(PushRefusal::NotConsecutive { expected: 4 })
    );
    assert_eq!(ring.last_seq(), 3);
    let mut full = ReplayRing::<u64, 3>::new(1, u64::MAX, 100);
    assert_eq!(full.push(0, 0, 1), Err(PushRefusal::SequenceExhausted));
}

#[test]
fn a_new_epoch_drops_everything_and_cannot_reuse_an_old_one() {
    let mut ring = filled(3);
    assert_eq!(ring.begin_epoch(1, 0), Err(EpochReused));
    assert_eq!(ring.begin_epoch(2, 7), Ok(()));
    assert_eq!(
        (ring.len(), ring.bytes(), ring.last_seq(), ring.epoch()),
        (0, 0, 7, 2)
    );
    assert_eq!(after(&ring, 1, 3), Err(ResetReason::EpochChanged));
    assert_eq!(after(&ring, 2, 6), Err(ResetReason::TooFarBehind));
}
