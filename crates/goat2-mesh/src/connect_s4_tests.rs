use super::*;

#[tokio::test(start_paused = true)]
async fn dropped_slot_cancels_hold_task() {
    let gate = DialGate::new(1, DIAL_HOLD);
    let slot = gate.admit(DialRank::Direct).await;
    let flag = slot.freed.clone();
    drop(slot);
    tokio::task::yield_now().await;
    assert_eq!(Arc::strong_count(&flag), 1);
}

#[tokio::test(start_paused = true)]
async fn live_dials_are_bounded_after_hold_expires() {
    let gate = DialGate::new(1, DIAL_HOLD);
    let first = gate.admit(DialRank::Direct).await;
    tokio::time::advance(DIAL_HOLD).await;
    tokio::task::yield_now().await;
    let second = gate.admit(DialRank::Direct).await;
    tokio::time::advance(DIAL_HOLD).await;
    tokio::task::yield_now().await;
    let third = tokio::time::timeout(Duration::from_millis(1), gate.admit(DialRank::Direct)).await;
    assert!(third.is_err(), "a third live dial exceeded the cap");
    drop((first, second));
}
