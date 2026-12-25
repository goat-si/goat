//! One arbitrary command on any well-formed ring of three slots. `well_formed` is kept by every command, so the results
//! hold for runs of any length, wraparound included. Each event carries its own sequence number, which shows a wrong slot.
use super::*;

const N: usize = 3;
type Ring = ReplayRing<u64, N>;

fn well_formed(r: &Ring) -> bool {
    if r.head >= N || r.len > N || r.bytes > r.max_bytes || (r.len as u64) > r.last_seq {
        return false;
    }
    let mut sum: u64 = 0;
    for offset in 0..N {
        match (&r.slots[(r.head + offset) % N], offset < r.len) {
            (Some(slot), true) => {
                if slot.item != r.last_seq - (r.len - 1 - offset) as u64 {
                    return false;
                }
                let Some(next) = sum.checked_add(slot.bytes) else {
                    return false;
                };
                sum = next;
            }
            (None, false) => {}
            _ => return false,
        }
    }
    sum == r.bytes
}

fn any_ring() -> Ring {
    let slot = || {
        if kani::any() {
            Some(Slot {
                item: kani::any(),
                bytes: kani::any(),
            })
        } else {
            None
        }
    };
    let r = ReplayRing {
        slots: [slot(), slot(), slot()],
        head: kani::any(),
        len: kani::any(),
        bytes: kani::any(),
        max_bytes: kani::any(),
        epoch: kani::any(),
        last_seq: kani::any(),
    };
    kani::assume(well_formed(&r));
    r
}

#[kani::proof]
#[kani::unwind(5)]
fn a_new_ring_is_well_formed() {
    assert!(well_formed(&Ring::new(
        kani::any(),
        kani::any(),
        kani::any()
    )));
}

#[kani::proof]
#[kani::unwind(5)]
fn a_push_keeps_both_bounds_and_the_run_of_sequences() {
    let mut r = any_ring();
    let (seq, bytes): (u64, u64) = (kani::any(), kani::any());
    let (last, len, max, head) = (r.last_seq, r.len, r.max_bytes, r.head);
    let out = r.push(seq, seq, bytes);
    assert!(well_formed(&r));
    match out {
        Ok(p) => {
            assert!(last < u64::MAX && seq == last + 1 && r.last_seq == seq);
            assert_eq!(p.kept, bytes <= max);
            assert_eq!(r.len, len - p.evicted + usize::from(p.kept));
            assert!(r.len > 0 || !p.kept);
        }
        Err(_) => {
            assert!(last == u64::MAX || seq != last + 1);
            assert!(r.last_seq == last && r.len == len);
        }
    }
    kani::cover!(
        out == Ok(Pushed {
            kept: true,
            evicted: 1
        }) && head == N - 1
    );
    kani::cover!(
        out == Ok(Pushed {
            kept: true,
            evicted: 3
        })
    );
    kani::cover!(
        out == Ok(Pushed {
            kept: false,
            evicted: 3
        })
    );
    kani::cover!(out == Err(PushRefusal::SequenceExhausted));
}

#[kani::proof]
#[kani::unwind(5)]
fn a_resume_has_every_later_event_or_a_reason() {
    let r = any_ring();
    let (epoch, cursor): (u64, u64) = (kani::any(), kani::any());
    match r.resume(epoch, cursor) {
        Ok(events) => {
            assert!(epoch == r.epoch && cursor <= r.last_seq);
            let mut next = cursor;
            for (seq, item) in events {
                assert!(seq == next + 1 && *item == seq);
                next = seq;
            }
            assert_eq!(next, r.last_seq);
            kani::cover!(next - cursor == 3);
            kani::cover!(next == cursor);
        }
        Err(ResetReason::EpochChanged) => assert!(epoch != r.epoch),
        Err(ResetReason::InvalidCursor) => assert!(cursor > r.last_seq),
        Err(ResetReason::TooFarBehind) => assert!(r.last_seq - cursor > r.len as u64),
    }
}

#[kani::proof]
#[kani::unwind(5)]
fn a_new_epoch_empties_the_ring_and_is_never_reused() {
    let mut r = any_ring();
    let (old, epoch): (u64, u64) = (r.epoch, kani::any());
    let out = r.begin_epoch(epoch, kani::any());
    assert!(well_formed(&r));
    assert_eq!(out.is_ok(), epoch > old);
    assert!(r.epoch >= old);
    if out.is_ok() {
        assert!(r.is_empty() && r.resume(old, kani::any()).is_err());
    }
    kani::cover!(out.is_ok());
    kani::cover!(out.is_err());
}
