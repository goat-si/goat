//! Lightweight cooperative cancellation token with synchronous child propagation.
//!
//! Zero external dependencies beyond `tokio::sync::Notify`. Safe across async cancellation
//! boundaries and lock-free on the hot `is_cancelled()` check.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::Notify;

#[derive(Debug, Default)]
struct CancelInner {
    cancelled: AtomicBool,
    notify: Notify,
    children: Mutex<Vec<Weak<CancelInner>>>,
}

/// Cooperative cancellation token supporting parent-to-child propagation and cancel-safe awaits.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    inner: Arc<CancelInner>,
}

impl CancellationToken {
    /// Creates a fresh uncancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` once [`Self::cancel`] has been called on this token or any ancestor.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// Cancels this token and all live child tokens synchronously (idempotent).
    ///
    /// Uses an explicit worklist and releases each mutex before descending so no lock is ever
    /// held across hierarchy levels.
    pub fn cancel(&self) {
        let mut worklist = vec![Arc::clone(&self.inner)];
        while let Some(node) = worklist.pop() {
            let children = {
                let mut guard = node.children.lock().unwrap_or_else(|e| e.into_inner());
                if node.cancelled.swap(true, Ordering::SeqCst) {
                    continue;
                }
                std::mem::take(&mut *guard)
            };
            node.notify.notify_waiters();
            for weak in children {
                if let Some(child) = weak.upgrade() {
                    worklist.push(child);
                }
            }
        }
    }

    /// Creates a child token that cancels automatically when `self` cancels.
    ///
    /// Cancelling the child does not cancel `self`. Dead child references are pruned on insert
    /// so long-lived parent tokens stay bounded in memory.
    pub fn child_token(&self) -> Self {
        let child = Arc::new(CancelInner::default());
        let mut guard = self
            .inner
            .children
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.inner.cancelled.load(Ordering::SeqCst) {
            child.cancelled.store(true, Ordering::SeqCst);
            return Self { inner: child };
        }
        guard.retain(|weak| weak.strong_count() > 0);
        guard.push(Arc::downgrade(&child));
        Self { inner: child }
    }

    /// Resolves once this token is cancelled (returns immediately if already cancelled).
    ///
    /// Cancel-safe: arms the waiter before re-checking the flag to prevent missed wakeups.
    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        loop {
            let notified = self.inner.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancel_wakes_waiters_and_propagates_to_children_only() {
        let parent = CancellationToken::new();
        let child = parent.child_token();
        let grandchild = child.child_token();

        // Cancelling a sibling child never cancels the parent.
        let sibling = parent.child_token();
        sibling.cancel();
        assert!(sibling.is_cancelled());
        assert!(!parent.is_cancelled());
        assert!(!child.is_cancelled());

        let wait_child = child.clone();
        let waiter = tokio::spawn(async move {
            wait_child.cancelled().await;
            true
        });
        tokio::task::yield_now().await;

        parent.cancel();
        assert!(parent.is_cancelled());
        assert!(child.is_cancelled());
        assert!(grandchild.is_cancelled());
        assert!(waiter.await.expect("join"));

        // A child created after parent cancellation starts already cancelled.
        let late = parent.child_token();
        assert!(late.is_cancelled());
        late.cancelled().await;
    }

    #[test]
    fn child_token_prunes_dropped_children() {
        let parent = CancellationToken::new();
        for _ in 0..32 {
            let ephemeral = parent.child_token();
            drop(ephemeral);
        }
        let _live = parent.child_token();
        let stored = parent.inner.children.lock().expect("children").len();
        assert_eq!(stored, 1);
    }
}
