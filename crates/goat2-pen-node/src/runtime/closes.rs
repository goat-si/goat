//! Wire closes the admission gate started and that have not been written yet.
//!
//! The gate closes a session synchronously for local I/O and sends its close frame from a task (P2-D's `Cut`). When
//! the same view change also closes the zero-relay gate (a revoke that leaves this node alone), the reach loop would
//! halt the uplinks right after, and the relay would then end the peer's session 4404 ("offline") before the 4401 that
//! tells it it was revoked. Go writes that close before its reach loop runs (`viewChanged` under `d.mu`,
//! `daemon.go:1300-1361`). Each such close holds a [`WireCloseGuard`] until its frame is written, and the reach loop
//! waits (bounded) for none to be left before it halts the uplinks.
//!
//! Owner: lane P2-A (runtime + control), for the P2-2a integration.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::Notify;

/// The closes in flight.
#[derive(Debug, Default)]
pub struct WireCloses {
    n: AtomicUsize,
    idle: Notify,
}

/// One close in flight; dropped once its frame was written (or the close gave up).
#[derive(Debug)]
pub struct WireCloseGuard(Arc<WireCloses>);

impl Drop for WireCloseGuard {
    fn drop(&mut self) {
        if self.0.n.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
        }
    }
}

impl WireCloses {
    /// Counts one close until the guard drops.
    pub fn begin(self: &Arc<Self>) -> WireCloseGuard {
        self.n.fetch_add(1, Ordering::SeqCst);
        WireCloseGuard(Arc::clone(self))
    }

    /// Closes in flight now.
    pub fn pending(&self) -> usize {
        self.n.load(Ordering::SeqCst)
    }

    /// Waits until no close is in flight, at most `within`; true when none was left.
    pub async fn settled(&self, within: Duration) -> bool {
        let wait = async {
            loop {
                let idle = self.idle.notified();
                tokio::pin!(idle);
                idle.as_mut().enable();
                if self.pending() == 0 {
                    return;
                }
                idle.await;
            }
        };
        tokio::time::timeout(within, wait).await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn settles_once_every_guard_dropped() {
        let c = Arc::new(WireCloses::default());
        assert!(c.settled(Duration::from_millis(10)).await);
        let a = c.begin();
        let b = c.begin();
        assert!(!c.settled(Duration::from_millis(20)).await);
        drop(a);
        assert_eq!(c.pending(), 1);
        let c2 = Arc::clone(&c);
        let waiter = tokio::spawn(async move { c2.settled(Duration::from_secs(5)).await });
        tokio::task::yield_now().await;
        drop(b);
        assert!(waiter.await.unwrap());
    }
}
