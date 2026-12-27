//! What the suites below share.

use std::time::Duration;

use goat2_contracts::{LogEvent, ThreadId};

use super::world::{World, ok};

/// The results that woke `thread`.
pub fn results(w: &World, thread: &ThreadId) -> Vec<String> {
    (w.host.store().read_after(thread, 0).unwrap().into_iter())
        .filter_map(|l| match l.event {
            LogEvent::InputAccepted(i) if i.client_request_id.starts_with("exchange-return:") => {
                Some(i.text)
            }
            _ => None,
        })
        .collect()
}

/// The first bot asked the second one, which works on it.
pub async fn asked(w: &World, a: &ThreadId, b: &ThreadId) {
    w.person(a, "what does it cost").await;
    ok(&w.send(&w.caller(a).await, b, "look up the price").await);
    w.finish(a, "I asked Scout.").await;
    w.read(b, "look up the price").await;
    w.caller(b).await;
}

pub async fn within(secs: u64, f: impl Fn() -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(secs) {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }
    false
}
