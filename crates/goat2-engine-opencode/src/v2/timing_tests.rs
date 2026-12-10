use std::time::Duration;

use super::*;

#[tokio::test]
async fn a_signal_wakes_every_waiter_and_stays_fired() {
    let signal = Signal::new();
    let waiter = tokio::spawn({
        let signal = signal.clone();
        async move { signal.cancelled().await }
    });
    assert!(!signal.aborted());
    signal.abort();
    waiter.await.unwrap();
    assert!(signal.aborted());
    signal.cancelled().await;
    assert_eq!(signal.guard(async { 1 }).await, Err(Cancelled));
}

#[tokio::test]
async fn bounded_returns_the_value_times_out_and_follows_its_parent() {
    assert_eq!(
        bounded(Duration::from_secs(5), None, |_| async { 7 }).await,
        Ok(7)
    );
    let slow = bounded(Duration::from_millis(20), None, |_| {
        std::future::pending::<()>()
    })
    .await;
    assert_eq!(slow, Err(Cancelled));
    let parent = Signal::new();
    let child_signal = std::sync::Arc::new(std::sync::Mutex::new(None));
    let seen = child_signal.clone();
    let running = tokio::spawn({
        let parent = parent.clone();
        async move {
            bounded(Duration::from_secs(30), Some(&parent), |signal| {
                *seen.lock().unwrap() = Some(signal);
                std::future::pending::<()>()
            })
            .await
        }
    });
    // Bounded poll until the operation runs (it records its own signal), then abort the parent.
    for _ in 0..400 {
        if child_signal.lock().unwrap().is_some() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        child_signal.lock().unwrap().is_some(),
        "the operation started"
    );
    parent.abort();
    assert_eq!(running.await.unwrap(), Err(Cancelled));
    // The operation's own signal fires too, as the TS controller aborted.
    assert!(child_signal.lock().unwrap().as_ref().unwrap().aborted());
    assert_eq!(
        bounded(Duration::from_secs(5), Some(&parent), |_| async { 1 }).await,
        Err(Cancelled)
    );
}

#[tokio::test]
async fn the_real_delay_sleeps_or_ends_on_its_signal() {
    let wait = delay();
    assert_eq!(wait(Duration::from_millis(5), Signal::new()).await, Ok(()));
    let signal = Signal::new();
    signal.abort();
    assert_eq!(wait(Duration::from_secs(60), signal).await, Err(Cancelled));
}
