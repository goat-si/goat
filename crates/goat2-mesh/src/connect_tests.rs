use std::sync::atomic::AtomicUsize;

use super::*;

const MS: fn(u64) -> Duration = Duration::from_millis;

#[test]
fn retry_delay_matches_v1_for_every_edge() {
    // v1 supervisor.test.ts:120-142 and loopbackHost.test.ts:69-73 (remote values)
    for huge in [
        100.0,
        1_024.0,
        10_000.0,
        9_007_199_254_740_991.0,
        f64::MAX,
        f64::INFINITY,
    ] {
        assert_eq!(retry_delay(huge, 0.0, false), MS(150_000));
        assert_eq!(retry_delay(huge, 0.5, false), MS(225_000));
        assert_eq!(retry_delay(huge, 1.0, false), MS(300_000));
    }
    assert_eq!(retry_delay(-1.0, 0.0, false), MS(1_000));
    assert_eq!(retry_delay(-1.0, 1.0, false), MS(2_000));
    assert_eq!(retry_delay(f64::NAN, 0.5, false), MS(1_500));
    assert_eq!(retry_delay(0.0, -1.0, false), MS(1_000));
    assert_eq!(retry_delay(0.0, 2.0, false), MS(2_000));
    assert_eq!(retry_delay(0.0, f64::NAN, false), MS(1_000));
    assert_eq!(retry_delay(0.0, f64::INFINITY, false), MS(2_000));
    assert_eq!(retry_delay(0.0, f64::NEG_INFINITY, false), MS(1_000));
    assert_eq!(retry_delay(3.0, 1.0, false), MS(16_000));
    // a connection that was up retries first within 125-250 ms
    assert_eq!(retry_delay(0.0, 0.0, true), MS(125));
    assert_eq!(retry_delay(0.0, 1.0, true), MS(250));
    assert_eq!(retry_delay(1.0, 1.0, true), MS(4_000));
}

#[test]
fn established_reconnect_delay_spreads_across_bounded_jitter() {
    assert_eq!(established_reconnect_delay(0.0), ESTABLISHED_RECONNECT_MIN);
    assert_eq!(established_reconnect_delay(1.0), ESTABLISHED_RECONNECT_MAX);
    assert_eq!(established_reconnect_delay(0.5), MS(1_500));
    assert_eq!(
        established_reconnect_delay(f64::NAN),
        ESTABLISHED_RECONNECT_MIN
    );
    assert_eq!(established_reconnect_delay(-1.0), ESTABLISHED_RECONNECT_MIN);
    assert_eq!(established_reconnect_delay(2.0), ESTABLISHED_RECONNECT_MAX);
    let spread: Vec<Duration> = (0..30)
        .map(|i| established_reconnect_delay(i as f64 / 29.0))
        .collect();
    assert!(
        spread
            .iter()
            .all(|d| *d >= ESTABLISHED_RECONNECT_MIN && *d <= ESTABLISHED_RECONNECT_MAX)
    );
    assert!(
        spread
            .last()
            .unwrap()
            .saturating_sub(*spread.first().unwrap())
            >= MS(1_500)
    );
}

#[tokio::test(start_paused = true)]
async fn four_dial_at_once_and_a_freed_slot_goes_to_a_direct_waiter_first() {
    let gate = DialGate::default();
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(gate.admit(DialRank::Relayed).await);
    }
    let order = Arc::new(Mutex::new(Vec::new()));
    let waiter = |rank, name: &'static str| {
        let (gate, order) = (gate.clone(), order.clone());
        tokio::spawn(async move {
            let slot = gate.admit(rank).await;
            order.lock().unwrap().push(name);
            slot
        })
    };
    let relayed = waiter(DialRank::Relayed, "relayed");
    tokio::task::yield_now().await;
    let direct = waiter(DialRank::Direct, "direct");
    tokio::task::yield_now().await;
    assert_eq!(gate.in_flight(), 4);
    drop(held.pop());
    let direct_slot = direct.await.unwrap();
    assert_eq!(*order.lock().unwrap(), vec!["direct"]);
    drop(held.pop());
    let _relayed_slot = relayed.await.unwrap();
    drop(direct_slot);
    assert_eq!(gate.max_in_flight(), 4);
    assert_eq!(gate.in_flight(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_slot_held_past_5_s_is_freed_for_the_next_dial() {
    let gate = DialGate::new(1, DIAL_HOLD);
    let _stuck = gate.admit(DialRank::Direct).await;
    let start = tokio::time::Instant::now();
    let _next = gate.admit(DialRank::Direct).await;
    assert_eq!(start.elapsed(), DIAL_HOLD);
}

#[tokio::test(start_paused = true)]
async fn a_panic_under_the_gate_lock_does_not_fail_later_dials() {
    let gate = DialGate::new(1, DIAL_HOLD);
    let poisoner = gate.clone();
    let _ = std::thread::spawn(move || {
        let _held = poisoner.state.lock();
        panic!("poison the dial gate");
    })
    .join();
    assert!(gate.state.is_poisoned());
    let slot = gate.admit(DialRank::Direct).await;
    assert_eq!(gate.in_flight(), 1);
    drop(slot);
    assert_eq!(gate.in_flight(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_waiter_that_gives_up_leaks_no_slot() {
    let gate = DialGate::new(1, DIAL_HOLD);
    let first = gate.admit(DialRank::Direct).await;
    let gave_up = tokio::time::timeout(MS(10), gate.admit(DialRank::Direct)).await;
    assert!(gave_up.is_err());
    drop(first); // passes over the dropped waiter back to the pool
    assert_eq!(gate.in_flight(), 0);
    let again = tokio::time::timeout(MS(1), gate.admit(DialRank::Direct)).await;
    assert!(again.is_ok(), "the slot came back");
    drop(again);
    // the hold timers of freed slots free nothing twice
    tokio::time::advance(DIAL_HOLD * 2).await;
    tokio::task::yield_now().await;
    assert_eq!(gate.in_flight(), 0);
    let _a = gate.admit(DialRank::Direct).await;
    assert!(
        tokio::time::timeout(MS(1), gate.admit(DialRank::Direct))
            .await
            .is_err(),
        "still one slot"
    );
}

#[tokio::test(start_paused = true)]
async fn thirty_remotes_waking_together_dial_jittered_and_never_more_than_four_at_once() {
    let gate = DialGate::default();
    let now = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let start = tokio::time::Instant::now();
    let tasks: Vec<_> = (0..30)
        .map(|i| {
            let (gate, now, peak) = (gate.clone(), now.clone(), peak.clone());
            tokio::spawn(async move {
                // each remote's first retry after a wake, its own random draw
                tokio::time::sleep(retry_delay(0.0, i as f64 / 29.0, true)).await;
                let began = start.elapsed();
                let _slot = gate.admit(DialRank::Relayed).await;
                let admitted = start.elapsed();
                assert!(admitted >= began);
                let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(n, Ordering::SeqCst);
                tokio::time::sleep(MS(300)).await; // the dial
                now.fetch_sub(1, Ordering::SeqCst);
                (began, admitted)
            })
        })
        .collect();
    let mut first_attempts = Vec::new();
    let mut admissions = Vec::new();
    for t in tasks {
        let (began, admitted) = t.await.unwrap();
        first_attempts.push(began);
        admissions.push(admitted);
    }
    assert_eq!(peak.load(Ordering::SeqCst), 4);
    assert_eq!(gate.max_in_flight(), 4);
    assert!(
        first_attempts
            .iter()
            .all(|d| *d >= MS(125) && *d <= MS(250))
    );
    assert!(
        first_attempts.windows(2).any(|w| w[0] != w[1]),
        "spread, not one instant"
    );
    // admission is the dial's start: 30 dials of 300 ms through 4 slots take at least 7 rounds after the wake
    let last = admissions.iter().max().unwrap();
    assert!(*last >= MS(125) + MS(300) * 7, "admitted at {last:?}");
}

#[tokio::test(start_paused = true)]
async fn waiters_that_give_up_leave_the_queue() {
    let gate = DialGate::new(1, DIAL_HOLD);
    let _held = gate.admit(DialRank::Direct).await;
    for _ in 0..100 {
        assert!(
            tokio::time::timeout(MS(1), gate.admit(DialRank::Relayed))
                .await
                .is_err()
        );
    }
    assert_eq!(gate.queued(), 0, "no stale entries");
}

#[tokio::test(start_paused = true)]
async fn a_slot_handed_to_a_waiter_that_then_gives_up_passes_on_once() {
    let gate = DialGate::new(1, DIAL_HOLD);
    let first = gate.admit(DialRank::Direct).await;
    let quitter = {
        let gate = gate.clone();
        tokio::spawn(async move { gate.admit(DialRank::Direct).await })
    };
    tokio::task::yield_now().await;
    let next = {
        let gate = gate.clone();
        tokio::spawn(async move { gate.admit(DialRank::Direct).await })
    };
    tokio::task::yield_now().await;
    assert_eq!(gate.queued(), 2);
    drop(first); // the slot goes into the quitter's channel
    quitter.abort(); // which gives up before receiving it: dropping it frees the slot to the next waiter
    let _ = quitter.await;
    let held = tokio::time::timeout(MS(1), next)
        .await
        .expect("passed on at once")
        .unwrap();
    assert_eq!(gate.in_flight(), 1);
    // the quitter's slot and the held one each have a hold timer: nothing is freed twice when they fire
    tokio::time::advance(DIAL_HOLD * 2).await;
    tokio::task::yield_now().await;
    assert_eq!(gate.in_flight(), 0);
    drop(held);
    assert_eq!(gate.in_flight(), 0);
    let _a = gate.admit(DialRank::Direct).await;
    assert!(
        tokio::time::timeout(MS(1), gate.admit(DialRank::Direct))
            .await
            .is_err(),
        "still one slot"
    );
}

#[tokio::test(start_paused = true)]
async fn one_rank_is_first_come_first_served_and_a_freed_slot_needs_no_clock() {
    let gate = DialGate::new(1, Duration::from_secs(3600));
    let first = gate.admit(DialRank::Relayed).await;
    let order = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = Vec::new();
    for name in ["a", "b", "c"] {
        let (gate, order) = (gate.clone(), order.clone());
        tasks.push(tokio::spawn(async move {
            let slot = gate.admit(DialRank::Relayed).await;
            order.lock().unwrap().push(name);
            drop(slot);
        }));
        tokio::task::yield_now().await;
    }
    let start = tokio::time::Instant::now();
    drop(first);
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(*order.lock().unwrap(), vec!["a", "b", "c"]);
    assert_eq!(
        start.elapsed(),
        Duration::ZERO,
        "handed on without waiting for any timer"
    );
}

#[tokio::test(start_paused = true)]
async fn a_slot_freed_by_its_hold_timer_is_not_freed_again_when_dropped() {
    let gate = DialGate::new(1, DIAL_HOLD);
    let stuck = gate.admit(DialRank::Direct).await;
    let next = gate.admit(DialRank::Direct).await; // after 5 s
    assert_eq!(gate.in_flight(), 1);
    drop(stuck);
    assert_eq!(
        gate.in_flight(),
        1,
        "the late drop of the expired slot frees nothing"
    );
    drop(next);
    assert_eq!(gate.in_flight(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_slot_that_expired_before_its_waiter_ran_is_not_used() {
    let gate = DialGate::new(1, DIAL_HOLD);
    let first = gate.admit(DialRank::Direct).await;
    let mut late = std::pin::pin!(gate.admit(DialRank::Direct));
    // queue it, then don't poll it again for a while
    std::future::poll_fn(|cx| {
        assert!(late.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    drop(first); // the slot goes into the late waiter's channel...
    tokio::time::advance(DIAL_HOLD + MS(1)).await; // ...and its hold timer frees it before the waiter runs
    tokio::task::yield_now().await;
    assert_eq!(gate.in_flight(), 0);
    let slot = late.await; // it waits again and gets a live slot from the pool
    assert_eq!(gate.in_flight(), 1);
    drop(slot);
    assert_eq!(gate.in_flight(), 0);
}

/// One order for grants, releases and ticks (lane D, mesh-30 phase 2): a slot's release, by drop or by the 5 s hold,
/// lands on the same counter as the grants around it, so slots in flight can be recounted exactly.
#[tokio::test(start_paused = true)]
async fn grants_releases_and_ticks_share_one_order() {
    let gate = DialGate::new(2, Duration::from_secs(5));
    let a = gate.admit(DialRank::Direct).await;
    let b = gate.admit(DialRank::Direct).await;
    assert!(a.granted() < b.granted());
    let (a_released, b_released) = (a.released(), b.released());
    assert_eq!(a_released.load(Ordering::SeqCst), 0, "not released yet");
    let tick = gate.tick();
    assert!(tick > b.granted());
    drop(a);
    let at = a_released.load(Ordering::SeqCst);
    assert!(at > tick);
    // b is still held when the 5 s hold frees its slot: the release still gets its place in the order
    tokio::time::sleep(Duration::from_secs(6)).await;
    let bt = b_released.load(Ordering::SeqCst);
    assert!(bt > at, "{bt} after {at}");
    let c = gate.admit(DialRank::Direct).await;
    assert!(c.granted() > bt);
    drop(b);
    assert_eq!(
        b_released.load(Ordering::SeqCst),
        bt,
        "a slot is released once"
    );
}

/// Lane D review of b95bf1705fd: a slot that is freed (by its drop or by the hold timer, racing at the hold's
/// deadline on a multi-threaded runtime) always shows its release in the order once the drop returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_freed_slot_always_shows_its_release() {
    for _ in 0..200 {
        let gate = DialGate::new(1, Duration::from_millis(1));
        let slot = gate.admit(DialRank::Direct).await;
        let released = slot.released();
        // race the 1 ms hold timer against the drop
        tokio::time::sleep(Duration::from_millis(1)).await;
        drop(slot);
        assert!(released.load(Ordering::SeqCst) > 0);
        assert_eq!(gate.in_flight(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn dial_gate_for_mesh_size_scales_slots_for_100_to_1000_peers() {
    assert_eq!(slots_for_mesh_size(4), DIAL_SLOTS);
    assert_eq!(slots_for_mesh_size(32), DIAL_SLOTS);
    assert_eq!(slots_for_mesh_size(100), 7);
    assert_eq!(slots_for_mesh_size(512), MAX_DIAL_SLOTS);
    assert_eq!(slots_for_mesh_size(1_000), MAX_DIAL_SLOTS);

    let gate = DialGate::for_mesh_size(1_000);
    let mut held = Vec::new();
    for _ in 0..MAX_DIAL_SLOTS {
        held.push(gate.admit(DialRank::Direct).await);
    }
    assert_eq!(gate.in_flight(), MAX_DIAL_SLOTS);
    assert!(
        tokio::time::timeout(MS(1), gate.admit(DialRank::Direct))
            .await
            .is_err(),
        "capped at MAX_DIAL_SLOTS"
    );
    drop(held);
    assert_eq!(gate.in_flight(), 0);
}

#[tokio::test(start_paused = true)]
async fn dial_gate_resize_grows_for_100_peers_and_wakes_waiters_by_rank() {
    let gate = DialGate::default();
    assert_eq!(gate.capacity(), DIAL_SLOTS);
    let mut held = Vec::new();
    for _ in 0..DIAL_SLOTS {
        held.push(gate.admit(DialRank::Relayed).await);
    }
    let order = Arc::new(Mutex::new(Vec::new()));
    let spawn_waiter = |rank, label: &'static str| {
        let (gate, order) = (gate.clone(), order.clone());
        tokio::spawn(async move {
            let slot = gate.admit(rank).await;
            order.lock().unwrap().push(label);
            slot
        })
    };
    let r1 = spawn_waiter(DialRank::Relayed, "r1");
    tokio::task::yield_now().await;
    let r2 = spawn_waiter(DialRank::Relayed, "r2");
    tokio::task::yield_now().await;
    let d1 = spawn_waiter(DialRank::Direct, "d1");
    tokio::task::yield_now().await;
    let d2 = spawn_waiter(DialRank::Direct, "d2");
    tokio::task::yield_now().await;
    assert_eq!(gate.queued(), 4);

    // Growing 4 -> 7 (100 peers) immediately wakes 3 waiters in rank+FIFO order: d1, d2, r1.
    gate.resize(slots_for_mesh_size(100));
    assert_eq!(gate.capacity(), 7);
    let s_d1 = tokio::time::timeout(MS(1), d1)
        .await
        .expect("d1 wakes on resize")
        .unwrap();
    let s_d2 = tokio::time::timeout(MS(1), d2)
        .await
        .expect("d2 wakes on resize")
        .unwrap();
    let s_r1 = tokio::time::timeout(MS(1), r1)
        .await
        .expect("r1 wakes on resize")
        .unwrap();
    assert_eq!(*order.lock().unwrap(), vec!["d1", "d2", "r1"]);
    assert_eq!(gate.in_flight(), 7);
    assert_eq!(gate.max_in_flight(), 7);
    assert_eq!(gate.queued(), 1);

    drop(held);
    drop((s_d1, s_d2, s_r1));
    let s_r2 = tokio::time::timeout(MS(1), r2)
        .await
        .expect("r2 wakes after releases")
        .unwrap();
    drop(s_r2);
    assert_eq!(gate.in_flight(), 0);
}

#[tokio::test(start_paused = true)]
async fn dial_gate_resize_shrink_absorbs_excess_without_underflow_or_leak() {
    let gate = DialGate::for_mesh_size(100);
    assert_eq!(gate.capacity(), 7);
    let mut held = Vec::new();
    for _ in 0..7 {
        held.push(gate.admit(DialRank::Direct).await);
    }
    let w1 = {
        let gate = gate.clone();
        tokio::spawn(async move { gate.admit(DialRank::Direct).await })
    };
    tokio::task::yield_now().await;
    let w2 = {
        let gate = gate.clone();
        tokio::spawn(async move { gate.admit(DialRank::Direct).await })
    };
    tokio::task::yield_now().await;
    assert_eq!(gate.queued(), 2);

    // Shrink 7 -> 4 while 7 are in flight.
    gate.resize(DIAL_SLOTS);
    assert_eq!(gate.capacity(), DIAL_SLOTS);
    assert_eq!(gate.in_flight(), 7);

    // First 3 drops are absorbed by the shrink; no waiter wakes yet.
    for expected in [6, 5, 4] {
        drop(held.pop());
        tokio::task::yield_now().await;
        assert_eq!(gate.in_flight(), expected);
        assert_eq!(gate.queued(), 2);
    }

    // 4th drop brings in_flight below 4, waking w1 only.
    drop(held.pop());
    let s_w1 = tokio::time::timeout(MS(1), w1)
        .await
        .expect("w1 wakes once in_flight < capacity")
        .unwrap();
    assert_eq!(gate.in_flight(), 4);
    assert_eq!(gate.queued(), 1);

    // Drop remaining slots and let hold timers expire: no underflow, no double-free.
    drop(held);
    drop(s_w1);
    let s_w2 = tokio::time::timeout(MS(1), w2)
        .await
        .expect("w2 wakes")
        .unwrap();
    drop(s_w2);
    tokio::time::advance(DIAL_HOLD * 2).await;
    tokio::task::yield_now().await;
    assert_eq!(gate.in_flight(), 0);

    // Verify exact capacity is still 4.
    let mut fresh = Vec::new();
    for _ in 0..4 {
        fresh.push(gate.admit(DialRank::Direct).await);
    }
    assert!(
        tokio::time::timeout(MS(1), gate.admit(DialRank::Direct))
            .await
            .is_err(),
        "capacity stays exactly 4 after shrink and hold-timer expiry"
    );
    drop(fresh);
    assert_eq!(gate.in_flight(), 0);
}

#[tokio::test(start_paused = true)]
async fn dial_gate_resize_handles_cancelled_waiters_and_bounds() {
    let gate = DialGate::new(2, DIAL_HOLD);
    let s1 = gate.admit(DialRank::Direct).await;
    let s2 = gate.admit(DialRank::Direct).await;

    let mut waiters = Vec::new();
    for _ in 0..4 {
        let gate = gate.clone();
        waiters.push(tokio::spawn(
            async move { gate.admit(DialRank::Direct).await },
        ));
        tokio::task::yield_now().await;
    }
    assert_eq!(gate.queued(), 4);

    // Abort the first two waiters right before growing the gate by 2 slots.
    let w1 = waiters.remove(0);
    let w2 = waiters.remove(0);
    w1.abort();
    w2.abort();
    let _ = w1.await;
    let _ = w2.await;

    gate.resize(4);
    let s3 = tokio::time::timeout(MS(1), waiters.remove(0))
        .await
        .expect("w3 wakes despite cancelled earlier waiters")
        .unwrap();
    let s4 = tokio::time::timeout(MS(1), waiters.remove(0))
        .await
        .expect("w4 wakes despite cancelled earlier waiters")
        .unwrap();
    assert_eq!(gate.in_flight(), 4);
    assert_eq!(gate.queued(), 0);

    // Clamping bounds: resize(0) clamps to 1 (never deadlocks); resize(huge) clamps to MAX_DIAL_SLOTS.
    gate.resize(0);
    assert_eq!(gate.capacity(), 1);
    drop((s1, s2, s3, s4));
    assert_eq!(gate.in_flight(), 0);
    let only = tokio::time::timeout(MS(1), gate.admit(DialRank::Direct))
        .await
        .expect("clamped capacity 1 still admits");
    assert!(
        tokio::time::timeout(MS(1), gate.admit(DialRank::Direct))
            .await
            .is_err(),
        "clamped at 1 slot"
    );
    drop(only);

    gate.resize(10_000);
    assert_eq!(gate.capacity(), MAX_DIAL_SLOTS);
}
