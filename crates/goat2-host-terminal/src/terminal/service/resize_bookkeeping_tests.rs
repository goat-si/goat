use super::*;

fn state() -> AttachedState {
    AttachedState {
        history: BoundedHistory::new(100, 1 << 10),
        epoch: 1,
        exited: None,
        size: (80, 24),
        size_seq: 0,
        last_seq: 0,
        output_seq: 0,
        handled: 0,
        leads: None,
        queued: Default::default(),
        next_queued: 0,
        suspend: Default::default(),
    }
}

/// Terra C review round 2: a guarded write may be dropped unwritten, so it never settles a
/// later request; a queued unguarded write settles a repeat of its own grid only.
#[test]
fn only_a_queued_unguarded_write_settles_a_repeat() {
    let mut s = state();
    assert!(s.settled_at((80, 24)), "nothing queued and the core has it");
    assert!(!s.settled_at((100, 40)));
    // A guarded 100x40 waits in the writer; asking for 80x24 must still go out.
    s.queue_resize((100, 40), false);
    assert!(!s.settled_at((80, 24)));
    assert!(!s.settled_at((100, 40)), "the guarded write may be dropped");
    s.queue_resize((80, 24), true);
    assert!(s.settled_at((80, 24)), "a repeat of the last sure write");
    assert!(!s.settled_at((100, 40)));

    // The other way round: an unguarded 100x40 waits; a guarded 80x24 goes out after it.
    let mut s = state();
    s.queue_resize((100, 40), true);
    assert!(!s.settled_at((80, 24)));
    assert!(s.settled_at((100, 40)));
    s.queue_resize((80, 24), false);
    assert!(
        !s.settled_at((100, 40)),
        "100x40 is no longer the last write"
    );
}

/// Terra C review round 3: a write that leaves the queue unwritten (its caller cancelled while
/// waiting for room) takes its own entry along, so the newest write still queued decides.
#[test]
fn a_dropped_write_leaves_the_newest_remaining_write_in_charge() {
    let mut s = state();
    let a = s.queue_resize((100, 40), true);
    let b = s.queue_resize((80, 24), true);
    assert!(s.settled_at((80, 24)));
    s.unqueue_resize(b);
    assert!(
        !s.settled_at((80, 24)),
        "100x40 is still queued and would win: 80x24 must be written again"
    );
    assert!(s.settled_at((100, 40)));
    // An older write leaving changes nothing for a newer one.
    let c = s.queue_resize((120, 40), true);
    s.unqueue_resize(a);
    assert!(s.settled_at((120, 40)));
    s.unqueue_resize(c);
    assert!(
        s.settled_at((80, 24)),
        "nothing queued: the core's grid decides"
    );
}
