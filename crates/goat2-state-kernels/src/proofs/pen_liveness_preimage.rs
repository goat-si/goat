//! One arbitrary step from any clock state, so the results hold for runs of any length.
use super::*;

fn any_clock() -> LivenessClock {
    let mut c = LivenessClock::new(kani::any(), kani::any());
    c.anchored = kani::any();
    c.mono_ns = kani::any();
    c.wall_ns = kani::any();
    c.unanswered_ns = kani::any();
    kani::assume(c.anchored || c.unanswered_ns == 0);
    c
}

#[kani::proof]
fn settings_are_never_zero() {
    let c = LivenessClock::new(kani::any(), kani::any());
    assert!(c.timeout_ns > 0 && c.stall_ns > 0);
}

#[kani::proof]
fn a_tick_counts_only_time_that_was_not_a_pause() {
    let before = any_clock();
    let mut after = before.clone();
    let (mono, wall): (u64, u64) = (kani::any(), kani::any());
    let out = after.tick(mono, wall);
    let mono_step = mono.saturating_sub(before.mono_ns);
    let paused =
        mono_step >= before.stall_ns || wall.saturating_sub(before.wall_ns) >= before.stall_ns;

    assert_eq!(out == Tick::Stalled, before.anchored && paused);
    if out == Tick::Stalled || !before.anchored {
        assert_eq!(after.unanswered_ns, before.unanswered_ns);
    }
    if out == Tick::Dead {
        assert!(before.anchored && after.unanswered_ns >= after.timeout_ns);
    }
    assert!(after.unanswered_ns >= before.unanswered_ns);
    assert!(after.unanswered_ns - before.unanswered_ns <= mono_step);
    assert!(after.anchored == before.anchored);
    kani::cover!(out == Tick::Dead);
    kani::cover!(out == Tick::Stalled && mono_step < before.stall_ns);
    kani::cover!(out == Tick::Alive && before.anchored && wall < before.wall_ns);
}

/// A caller that stops at the first Dead never counts more than the timeout and one stall threshold.
#[kani::proof]
fn the_count_is_bounded_until_dead() {
    let mut c = any_clock();
    kani::assume(c.unanswered_ns < c.timeout_ns);
    let out = c.tick(kani::any(), kani::any());
    assert!(u128::from(c.unanswered_ns) < u128::from(c.timeout_ns) + u128::from(c.stall_ns));
    assert!(out == Tick::Dead || c.unanswered_ns < c.timeout_ns);
    kani::cover!(c.unanswered_ns > c.timeout_ns);
}

#[kani::proof]
fn a_repeated_probe_changes_nothing_and_a_pong_clears() {
    let before = any_clock();
    let mut after = before.clone();
    after.on_probe_sent(kani::any(), kani::any());
    assert!(after.anchored);
    if before.anchored {
        assert!(after == before);
    } else {
        assert_eq!(after.unanswered_ns, 0);
    }
    after.on_pong(kani::any(), kani::any());
    assert!(!after.anchored && after.unanswered_ns == 0);
    assert_eq!(after.tick(kani::any(), kani::any()), Tick::Alive);
    kani::cover!(before.anchored && before.unanswered_ns > 0);
}

fn same(a: &[u8; 4], b: &[u8; 4]) -> bool {
    a == b
}

#[kani::proof]
#[kani::unwind(6)]
fn a_bound_uplink_is_replaced_only_by_its_own_commitment() {
    let mut slot = UplinkSlot::<[u8; 4]> {
        live: kani::any(),
        bound: kani::any(),
    };
    kani::assume(slot.live || slot.bound.is_none());
    let before = slot.clone();
    let presented: Option<[u8; 4]> = kani::any();
    let out = slot.authenticate(presented, same);
    match out {
        Ok(taken) => {
            assert!(before.bound.is_none() || before.bound == presented);
            assert_eq!(taken == Takeover::Replaced, before.live);
            assert!(slot.live && slot.bound == presented);
        }
        Err(_) => {
            assert!(before.bound.is_some() && before.bound != presented);
            assert!(slot == before);
        }
    }
    kani::cover!(out == Ok(Takeover::Replaced) && before.bound.is_some());
    kani::cover!(out.is_err() && presented.is_none());
}

#[kani::proof]
#[kani::unwind(6)]
fn an_upgrade_is_admitted_only_with_every_commitment_that_applies() {
    let presented: Option<[u8; 4]> = kani::any();
    let active: Option<[u8; 4]> = kani::any();
    let named: Option<[u8; 4]> = kani::any();
    let malformed: bool = kani::any();
    let required: bool = kani::any();
    let entitled = match &named {
        _ if malformed => Entitled::Malformed,
        Some(c) => Entitled::Commitment(c),
        None => Entitled::Open,
    };
    let out = admit_upgrade(
        presented.as_ref(),
        required,
        entitled,
        active.as_ref(),
        same,
    );
    let want = !malformed
        && (presented.is_some() || !required)
        && (named.is_none() || named == presented)
        && (active.is_none() || active == presented);
    assert_eq!(out.is_ok(), want);
    kani::cover!(out.is_ok() && named.is_some() && active.is_some());
    kani::cover!(out == Err(RouteRefusal::WrongPreimage) && presented.is_some());
}

/// Every token up to 20 bytes: the prefix, the shortest length and the alphabet. A unit test checks the longest length.
#[kani::proof]
#[kani::unwind(22)]
fn an_accepted_token_has_the_prefix_and_the_alphabet() {
    let bytes: [u8; 20] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let Some(token) = bytes.get(..len) else {
        return;
    };
    if valid_route_token(token) {
        assert!(len >= 19 && token.starts_with(b"rt-"));
        let i: usize = kani::any();
        kani::assume(i < len);
        assert!(bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_');
        kani::cover!(len == 20);
    }
}
