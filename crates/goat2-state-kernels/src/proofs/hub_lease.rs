//! One arbitrary command on any well-formed lease. `well_formed` is itself kept by every command, so the results hold for
//! runs of any length. That two machines never act at once spans machines: `formal/tla/HubLease.tla` checks it.
use super::*;

fn any_lease() -> Lease<u8> {
    Lease {
        holder: kani::any(),
        seq: kani::any(),
        fence: kani::any(),
        ttl_ms: kani::any(),
        takeover_wait_ms: kani::any(),
        expires_at_ms: kani::any(),
        hand_back_to: kani::any(),
        pending: if kani::any() {
            Some(Pending {
                machine: kani::any(),
                since_wall_ms: kani::any(),
            })
        } else {
            None
        },
    }
}

fn well_formed(l: &HubLease<u8>) -> bool {
    l.lease.as_ref().is_none_or(|x| {
        x.seq > 0
            && x.ttl_ms > 0
            && x.ttl_ms <= x.takeover_wait_ms
            && x.takeover_wait_ms <= MAX_TTL_MS
            // Nobody can be told it may act for longer than a takeover waits.
            && x.expires_at_ms.saturating_sub(l.clock_ms) <= x.takeover_wait_ms
    })
}

fn any_state() -> HubLease<u8> {
    let l = HubLease {
        clock_ms: kani::any(),
        lease: if kani::any() { Some(any_lease()) } else { None },
    };
    kani::assume(well_formed(&l));
    l
}

fn any_ask() -> Ask<u8> {
    Ask {
        machine: kani::any(),
        ttl_ms: kani::any(),
        wall_ms: kani::any(),
        waited: if kani::any() {
            Some(Waited {
                fence: kani::any(),
                ms: kani::any(),
            })
        } else {
            None
        },
        eligible: kani::any(),
        primary: kani::any(),
    }
}

#[kani::proof]
fn a_new_lease_is_well_formed() {
    assert!(well_formed(&HubLease::new()));
}

#[kani::proof]
fn a_grant_needs_a_lapsed_lease_a_full_wait_and_a_higher_fence() {
    let before = any_state();
    let mut after = before.clone();
    let (now, fence, ask) = (kani::any(), kani::any(), any_ask());
    let out = after.acquire(now, fence, ask.clone());
    assert!(well_formed(&after));
    let clock = after.clock_ms;
    assert!(clock >= before.clock_ms && clock >= now);

    if out == Ok(Outcome::Granted) {
        let Some(new) = &after.lease else {
            panic!("granted without a lease")
        };
        assert!(ask.eligible && ask.wall_ms.abs_diff(clock) <= MAX_SKEW_MS);
        assert!(new.holder == ask.machine && new.fence == fence);
        assert!(new.hand_back_to.is_none() && new.pending.is_none());
        if let Some(old) = &before.lease {
            assert!(!old.live_at(clock));
            // After a hand-back only the primary machine is served until the reserve ran out.
            if old.hand_back_to.is_some_and(|to| to != ask.machine) {
                assert!(clock >= old.expires_at_ms.saturating_add(2 * old.takeover_wait_ms));
                kani::cover!(true);
            }
            assert!(new.fence > old.fence && new.seq == old.seq + 1);
            if old.holder == ask.machine {
                assert!(new.takeover_wait_ms >= old.takeover_wait_ms);
            } else {
                assert!(
                    old.pending
                        .as_ref()
                        .is_some_and(|p| p.machine == ask.machine)
                );
                assert!(
                    ask.waited
                        .is_some_and(|w| w.fence == old.fence && w.ms >= old.takeover_wait_ms)
                );
            }
            kani::cover!(old.holder != ask.machine);
            kani::cover!(old.hand_back_to.is_some());
        }
    }
    kani::cover!(out == Err(LeaseRefusal::StaleFence));
    kani::cover!(out == Err(LeaseRefusal::SequenceExhausted));
}

#[kani::proof]
fn an_answer_without_a_grant_keeps_holder_fence_and_sequence() {
    let before = any_state();
    let mut after = before.clone();
    let ask = any_ask();
    let out = after.acquire(kani::any(), kani::any(), ask.clone());
    if out != Ok(Outcome::Granted) {
        assert_eq!(before.lease.is_some(), after.lease.is_some());
        if let (Some(old), Some(new)) = (&before.lease, &after.lease) {
            assert!(new.holder == old.holder && new.fence == old.fence && new.seq == old.seq);
            assert!(new.expires_at_ms >= old.expires_at_ms);
            assert!(new.takeover_wait_ms >= old.takeover_wait_ms);
            if out != Ok(Outcome::Renewed) || old.hand_back_to.is_some() {
                assert_eq!(new.expires_at_ms, old.expires_at_ms);
            }
            if out == Ok(Outcome::Renewed) {
                assert!(old.holder == ask.machine && old.live_at(after.clock_ms));
            }
            if out.is_err() {
                assert!(new == old);
            }
            kani::cover!(out == Ok(Outcome::Renewed) && new.expires_at_ms > old.expires_at_ms);
            kani::cover!(out == Ok(Outcome::Renewed) && new.ttl_ms < old.ttl_ms);
            kani::cover!(out == Ok(Outcome::Held) && new.pending != old.pending);
            kani::cover!(out == Ok(Outcome::Held) && new.hand_back_to != old.hand_back_to);
        }
    }
}

#[kani::proof]
fn a_confirmation_needs_the_live_fence_and_never_outlasts_the_wait() {
    let before = any_state();
    let mut after = before.clone();
    let (now, machine, fence, margin, wall): (u64, u8, u64, u64, u64) = kani::any();
    let left = after.check(now, &machine, fence, margin, wall);
    assert!(well_formed(&after) && after.lease == before.lease);
    if let Some(left) = left {
        let Some(lease) = &after.lease else {
            panic!("confirmed without a lease")
        };
        assert!(lease.holder == machine && lease.fence == fence && lease.live_at(after.clock_ms));
        assert!(left > 0 && left <= lease.takeover_wait_ms);
        assert!(
            u128::from(after.clock_ms) + u128::from(left) + u128::from(margin)
                == u128::from(lease.expires_at_ms)
        );
        assert!(wall.abs_diff(after.clock_ms) <= MAX_SKEW_MS);
    }
    kani::cover!(left.is_some() && margin > 0);
    kani::cover!(left.is_none() && after.lease.is_some());
}

#[kani::proof]
fn a_new_term_extends_only_a_live_lease() {
    let before = any_state();
    let mut after = before.clone();
    after.term_grace(kani::any());
    assert!(well_formed(&after));
    if let (Some(old), Some(new)) = (&before.lease, &after.lease) {
        assert!(new.fence == old.fence && new.holder == old.holder);
        assert!(new.expires_at_ms >= old.expires_at_ms);
        if !old.live_at(before.clock_ms) {
            assert!(new == old && !new.live_at(after.clock_ms));
        }
        kani::cover!(new.expires_at_ms > old.expires_at_ms);
    }
}

#[kani::proof]
fn a_new_primary_only_voids_a_hand_back() {
    let before = any_state();
    let mut after = before.clone();
    let primary: Option<u8> = kani::any();
    after.set_primary(primary.as_ref());
    assert!(well_formed(&after));
    if let (Some(old), Some(new)) = (&before.lease, &after.lease) {
        assert!(new.hand_back_to.is_none() || new.hand_back_to == primary);
        assert!(new.expires_at_ms == old.expires_at_ms && new.fence == old.fence);
        kani::cover!(old.hand_back_to.is_some() && new.hand_back_to.is_none());
        kani::cover!(new.hand_back_to.is_some());
    }
}
