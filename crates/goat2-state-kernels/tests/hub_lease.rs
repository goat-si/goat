use goat2_state_kernels::hub_lease::*;

const T: u64 = 15_000;

fn ask(machine: &'static str, now: u64) -> Ask<&'static str> {
    Ask {
        machine,
        ttl_ms: T,
        wall_ms: now,
        waited: None,
        eligible: true,
        primary: false,
    }
}

fn waited(machine: &'static str, now: u64, fence: u64, ms: u64) -> Ask<&'static str> {
    Ask {
        waited: Some(Waited { fence, ms }),
        ..ask(machine, now)
    }
}

fn held_by_a() -> HubLease<&'static str> {
    let mut l = HubLease::new();
    assert_eq!(l.acquire(1_000, 5, ask("a", 1_000)), Ok(Outcome::Granted));
    l
}

#[test]
fn a_live_lease_is_renewed_by_its_holder_and_refused_to_others() {
    let mut l = held_by_a();
    assert_eq!(l.acquire(2_000, 6, ask("b", 2_000)), Ok(Outcome::Held));
    assert_eq!(l.acquire(3_000, 7, ask("a", 3_000)), Ok(Outcome::Renewed));
    let lease = l.lease().expect("held");
    assert_eq!(
        (lease.fence, lease.seq, lease.expires_at_ms),
        (5, 1, 18_000)
    );
    assert_eq!(l.check(4_000, &"a", 5, 4_000, 4_000), Some(10_000));
    assert_eq!(l.check(4_000, &"a", 6, 0, 4_000), None);
    assert_eq!(l.check(4_000, &"b", 5, 0, 4_000), None);
    assert_eq!(l.check(14_000, &"a", 5, 4_000, 14_000), None);
}

#[test]
fn a_takeover_asks_first_and_waits_in_full() {
    let mut l = held_by_a();
    // The first ask only records the takeover, whatever wait it claims.
    assert_eq!(
        l.acquire(16_000, 8, waited("b", 16_000, 5, T)),
        Ok(Outcome::Held)
    );
    assert_eq!(
        l.lease()
            .and_then(|x| x.pending.as_ref())
            .map(|p| p.machine),
        Some("b")
    );
    assert_eq!(
        l.acquire(30_999, 9, waited("b", 30_999, 5, T - 1)),
        Ok(Outcome::Held)
    );
    assert_eq!(
        l.acquire(31_000, 10, waited("b", 31_000, 5, T)),
        Ok(Outcome::Granted)
    );
    let lease = l.lease().expect("held");
    assert_eq!((lease.holder, lease.seq, lease.fence), ("b", 2, 10));
}

#[test]
fn a_wait_timed_against_an_older_lease_does_not_count() {
    let mut l = held_by_a();
    assert_eq!(l.acquire(16_000, 8, ask("b", 16_000)), Ok(Outcome::Held));
    assert_eq!(l.acquire(16_500, 9, ask("a", 16_500)), Ok(Outcome::Granted));
    assert_eq!(
        l.acquire(40_000, 11, waited("b", 40_000, 5, 60_000)),
        Ok(Outcome::Held)
    );
    assert_eq!(l.lease().map(|x| x.holder), Some("a"));
}

#[test]
fn a_shorter_renewal_keeps_the_longer_takeover_wait() {
    let mut l = HubLease::new();
    let long = Ask {
        ttl_ms: 100,
        ..ask("a", 0)
    };
    assert_eq!(l.acquire(0, 1, long), Ok(Outcome::Granted));
    assert_eq!(l.check(0, &"a", 1, 0, 0), Some(100));
    // The record clock jumps; the renewal asks for a short lease.
    let short = Ask {
        ttl_ms: 10,
        ..ask("a", 91)
    };
    assert_eq!(l.acquire(91, 2, short), Ok(Outcome::Renewed));
    assert_eq!(l.lease().map(|x| x.takeover_wait_ms), Some(100));
    assert_eq!(l.acquire(101, 3, ask("b", 101)), Ok(Outcome::Held));
    assert_eq!(
        l.acquire(111, 4, waited("b", 111, 1, 10)),
        Ok(Outcome::Held)
    );
    assert_eq!(
        l.acquire(201, 5, waited("b", 201, 1, 100)),
        Ok(Outcome::Granted)
    );
    assert_eq!(l.lease().map(|x| x.takeover_wait_ms), Some(T));
}

#[test]
fn handing_back_stops_renewal_and_reserves_the_lease() {
    let mut l = held_by_a();
    let primary = |now| Ask {
        primary: true,
        ..ask("p", now)
    };
    assert_eq!(l.acquire(2_000, 6, primary(2_000)), Ok(Outcome::Held));
    assert_eq!(l.acquire(3_000, 7, ask("a", 3_000)), Ok(Outcome::Renewed));
    assert_eq!(l.lease().map(|x| x.expires_at_ms), Some(16_000));
    // Lapsed, but kept for the primary for two waits, from the old holder too.
    assert_eq!(l.acquire(16_000, 8, ask("a", 16_000)), Ok(Outcome::Held));
    assert_eq!(
        l.acquire(45_999, 9, waited("b", 45_999, 5, T)),
        Ok(Outcome::Held)
    );
    assert_eq!(
        l.acquire(46_000, 10, ask("a", 46_000)),
        Ok(Outcome::Granted)
    );

    let mut l = held_by_a();
    assert_eq!(l.acquire(2_000, 6, primary(2_000)), Ok(Outcome::Held));
    l.set_primary(Some(&"b"));
    assert_eq!(l.lease().and_then(|x| x.hand_back_to), None);
}

#[test]
fn an_abandoned_takeover_gives_way() {
    let mut l = held_by_a();
    assert_eq!(l.acquire(16_000, 8, ask("b", 16_000)), Ok(Outcome::Held));
    let pending = |l: &HubLease<&'static str>| {
        l.lease()
            .and_then(|x| x.pending.as_ref())
            .map(|p| p.machine)
    };
    assert_eq!(l.acquire(45_999, 9, ask("c", 45_999)), Ok(Outcome::Held));
    assert_eq!(pending(&l), Some("b"));
    assert_eq!(l.acquire(46_000, 10, ask("c", 46_000)), Ok(Outcome::Held));
    assert_eq!(pending(&l), Some("c"));
}

#[test]
fn term_grace_extends_only_a_lease_that_was_live() {
    let mut l = held_by_a();
    l.term_grace(50_000);
    assert_eq!(l.lease().map(|x| x.expires_at_ms), Some(65_000));
    let mut l = held_by_a();
    assert_eq!(l.check(16_000, &"a", 5, 0, 16_000), None);
    l.term_grace(50_000);
    assert_eq!(l.lease().map(|x| x.expires_at_ms), Some(16_000));
}

#[test]
fn bad_asks_are_refused_and_change_nothing() {
    let mut l = held_by_a();
    let before = l.lease().cloned();
    let refused = |l: &mut HubLease<_>, a| l.acquire(2_000, 6, a);
    assert_eq!(
        refused(
            &mut l,
            Ask {
                ttl_ms: 0,
                ..ask("a", 2_000)
            }
        ),
        Err(LeaseRefusal::BadTtl)
    );
    assert_eq!(
        refused(
            &mut l,
            Ask {
                ttl_ms: MAX_TTL_MS + 1,
                ..ask("a", 2_000)
            }
        ),
        Err(LeaseRefusal::BadTtl)
    );
    assert_eq!(
        refused(&mut l, ask("a", 4_001)),
        Err(LeaseRefusal::ClockSkew)
    );
    assert_eq!(
        refused(
            &mut l,
            Ask {
                eligible: false,
                ..ask("a", 2_000)
            }
        ),
        Err(LeaseRefusal::Ineligible)
    );
    assert_eq!(
        l.acquire(20_000, 5, ask("a", 20_000)),
        Err(LeaseRefusal::StaleFence)
    );
    assert_eq!(l.lease().cloned(), before);
}

#[test]
fn the_record_clock_never_goes_back() {
    let mut l = held_by_a();
    assert_eq!(l.check(16_000, &"a", 5, 0, 16_000), None);
    // An older stamp cannot make the lapsed lease live again.
    assert_eq!(l.check(2_000, &"a", 5, 0, 16_000), None);
    assert_eq!(l.clock_ms(), 16_000);
}

#[test]
fn values_at_the_end_of_the_range_do_not_overflow() {
    let mut l = HubLease::new();
    assert_eq!(
        l.acquire(u64::MAX - 1, 1, ask("a", u64::MAX - 1)),
        Ok(Outcome::Granted)
    );
    assert_eq!(l.lease().map(|x| x.expires_at_ms), Some(u64::MAX));
    l.term_grace(u64::MAX);
    assert_eq!(l.check(u64::MAX, &"a", 1, u64::MAX, u64::MAX), None);
}
