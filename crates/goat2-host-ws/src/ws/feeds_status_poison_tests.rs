//! The providers flush after a holder of its subscription map panicked (a poisoned lock).

use super::*;
use futures_util::FutureExt as _;

/// Poisons `subs` the way a panicking holder would.
fn poison(subs: &ProvidersFlush) {
    let held = subs.clone();
    let _ = std::thread::spawn(move || {
        let _guard = held.lock();
        panic!("poison the providers flush map");
    })
    .join();
    assert!(subs.is_poisoned());
}

#[tokio::test]
async fn flush_providers_survives_a_poisoned_subscription_map() {
    let subs: ProvidersFlush = Arc::default();
    poison(&subs);
    // No subscription is registered, so the flush has nothing to wait for and returns at once.
    flush_providers(&subs).await;
}

#[tokio::test]
async fn a_poisoned_map_still_flushes_its_subscription_and_waits_for_its_answer() {
    let subs: ProvidersFlush = Arc::default();
    let (flush_tx, mut flush_rx) = mpsc::unbounded_channel();
    subs.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert("providers-1".into(), flush_tx);
    poison(&subs);
    let mut flush = std::pin::pin!(flush_providers(&subs));
    // First poll: the subscription is asked to send the list, and the flush waits for it.
    assert!(flush.as_mut().now_or_never().is_none());
    let done = flush_rx
        .try_recv()
        .expect("the registered subscription was asked to flush");
    assert!(flush.as_mut().now_or_never().is_none());
    // Once the subscription has queued the list, the flush returns.
    done.send(())
        .expect("the flush still waits for this answer");
    assert!(flush.as_mut().now_or_never().is_some());
}
