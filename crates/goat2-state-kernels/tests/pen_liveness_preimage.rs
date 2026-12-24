use goat2_state_kernels::pen_liveness_preimage::*;

const MS: u64 = 1_000_000;

fn clock() -> LivenessClock {
    LivenessClock::new(3_000 * MS, 1_000 * MS)
}

#[test]
fn dead_only_after_the_full_unanswered_timeout() {
    let mut c = clock();
    c.on_probe_sent(0, 0);
    for i in 1..=5 {
        assert_eq!(c.tick(i * 500 * MS, i * 500 * MS), Tick::Alive);
    }
    assert_eq!(c.tick(2_999 * MS, 2_999 * MS), Tick::Alive);
    assert_eq!(c.tick(3_000 * MS, 3_000 * MS), Tick::Dead);
}

#[test]
fn a_local_pause_is_not_counted_on_either_clock() {
    let mut c = clock();
    c.on_probe_sent(0, 0);
    assert_eq!(c.tick(500 * MS, 500 * MS), Tick::Alive);
    // Exactly the threshold on the monotonic clock.
    assert_eq!(c.tick(1_500 * MS, 1_500 * MS), Tick::Stalled);
    // Sleep: only the wall clock jumps.
    assert_eq!(c.tick(2_000 * MS, 12_000 * MS), Tick::Stalled);
    assert_eq!(c.unanswered_ns(), 500 * MS);
    // A wall clock that steps back counts as a normal tick.
    assert_eq!(c.tick(2_500 * MS, 7_000 * MS), Tick::Alive);
    assert_eq!(c.unanswered_ns(), 1_000 * MS);
}

#[test]
fn a_repeated_probe_keeps_the_anchor_and_a_pong_clears_it() {
    let mut c = clock();
    c.on_probe_sent(0, 0);
    c.tick(500 * MS, 500 * MS);
    c.on_probe_sent(600 * MS, 600 * MS);
    assert_eq!(c.unanswered_ns(), 500 * MS);
    assert_eq!(c.last_seen_ns(), (500 * MS, 500 * MS));
    c.on_pong(700 * MS, 700 * MS);
    assert!(!c.anchored());
    assert_eq!(c.unanswered_ns(), 0);
    assert_eq!(c.tick(90_000 * MS, 90_000 * MS), Tick::Alive);
}

#[test]
fn zero_settings_fall_back_to_the_defaults() {
    let c = LivenessClock::new(0, 0);
    assert_eq!(c.timeout_ns(), PONG_TIMEOUT_NS);
    assert_eq!(c.stall_ns(), STALL_THRESHOLD_NS);
}

#[test]
fn route_token_grammar() {
    let body = |n: usize| ["rt-", &"a".repeat(n)].concat();
    assert!(valid_route_token(body(16).as_bytes()));
    assert!(valid_route_token(body(256).as_bytes()));
    assert!(valid_route_token(b"rt-AZaz09-_AZaz09-_"));
    assert!(!valid_route_token(body(15).as_bytes()));
    assert!(!valid_route_token(body(257).as_bytes()));
    assert!(!valid_route_token(b"RT-aaaaaaaaaaaaaaaa"));
    assert!(!valid_route_token(b"rt-aaaaaaaaaaaaaaa "));
    assert!(!valid_route_token(b""));
}

fn same(a: &[u8; 2], b: &[u8; 2]) -> bool {
    a == b
}

#[test]
fn an_upgrade_needs_every_commitment_that_applies() {
    let (good, bad) = ([1, 2], [3, 4]);
    let admit = |p, need, ent, active| admit_upgrade(p, need, ent, active, same);
    assert_eq!(admit(None, false, Entitled::Open, None), Ok(()));
    assert_eq!(
        admit(None, true, Entitled::Open, None),
        Err(RouteRefusal::TokenRequired)
    );
    assert_eq!(
        admit(Some(&good), true, Entitled::Commitment(&good), Some(&good)),
        Ok(())
    );
    assert_eq!(
        admit(Some(&bad), false, Entitled::Commitment(&good), None),
        Err(RouteRefusal::WrongPreimage)
    );
    assert_eq!(
        admit(None, false, Entitled::Commitment(&good), None),
        Err(RouteRefusal::WrongPreimage)
    );
    // An entitlement whose commitment cannot be read admits nobody.
    assert_eq!(
        admit(Some(&good), false, Entitled::Malformed, None),
        Err(RouteRefusal::WrongPreimage)
    );
    assert_eq!(
        admit(Some(&bad), false, Entitled::Open, Some(&good)),
        Err(RouteRefusal::WrongPreimage)
    );
}

#[test]
fn a_bound_uplink_is_replaced_only_by_its_own_commitment() {
    let (good, bad) = ([1, 2], [3, 4]);
    let mut slot = UplinkSlot::new();
    assert_eq!(slot.authenticate(None, same), Ok(Takeover::First));
    // An uplink without a commitment protects nothing.
    assert_eq!(slot.authenticate(Some(good), same), Ok(Takeover::Replaced));
    assert_eq!(
        slot.authenticate(Some(bad), same),
        Err(RouteRefusal::WrongPreimage)
    );
    assert_eq!(
        slot.authenticate(None, same),
        Err(RouteRefusal::WrongPreimage)
    );
    assert_eq!(slot.commitment(), Some(&good));
    assert_eq!(slot.authenticate(Some(good), same), Ok(Takeover::Replaced));
    slot.release();
    assert!(!slot.is_live());
    assert_eq!(slot.authenticate(Some(bad), same), Ok(Takeover::First));
}
