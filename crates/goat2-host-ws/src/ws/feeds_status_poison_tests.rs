//! The providers flush after a holder of its subscription map panicked (a poisoned lock).

use super::*;

#[tokio::test]
async fn flush_providers_survives_a_poisoned_subscription_map() {
    let subs: ProvidersFlush = Arc::default();
    let held = subs.clone();
    let _ = std::thread::spawn(move || {
        let _guard = held.lock();
        panic!("poison the providers flush map");
    })
    .join();
    assert!(subs.is_poisoned());
    // No subscription is registered, so the flush has nothing to wait for and returns at once.
    flush_providers(&subs).await;
}
