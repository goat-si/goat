//! The phone's HTTP side of Pen, ported from the Go mobile bridge (L2-B core).
//!
//! - [tunnel_v2]: the relay's multiplexed client tunnel (`GET /v2/tunnel/<nodeId>`), falling back to a
//!   `/v1/client/<nodeId>` socket where the relay answers 404.
//! - [http_pool]: HTTP/1.1 keep-alive sessions over Pen byte streams, at most 2 live and 1 idle per node key, and the
//!   fetch-to-file and upload exchanges built on them.
//! - [owner_gen]: owner generations, so work made with a signed-out phone key never touches a newer key's work.
//! - [media_proxy]: the loopback Range proxy native players stream from.
//!
//! Nothing here starts a thread of its own; every task runs on the caller's tokio runtime.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

pub mod http_pool;
pub mod media_proxy;
pub mod owner_gen;
pub mod tunnel_v2;

/// A boxed, sendable future.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One reading of both clocks. `mono` stops while the device sleeps (Rust's `Instant` excludes suspend on Linux,
/// Android, iOS and macOS); `wall` keeps running. A gap between them marks a sleep, after which sockets rarely still
/// work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockReading {
    /// Monotonic time since the clock's origin.
    pub mono: Duration,
    /// Wall-clock time since the Unix epoch.
    pub wall: Duration,
}

impl ClockReading {
    /// Time from `since` to `self` on each clock, or `None` when either clock went backwards.
    pub fn elapsed_since(&self, since: ClockReading) -> Option<(Duration, Duration)> {
        let mono = self.mono.checked_sub(since.mono)?;
        let wall = self.wall.checked_sub(since.wall)?;
        Some((mono, wall))
    }

    /// Whether `since..self` is at least `max_age` by either clock, spans a device sleep (wall time ahead of
    /// monotonic time by more than `sleep_gap`), or a clock went backwards.
    pub fn stale(&self, since: ClockReading, max_age: Duration, sleep_gap: Duration) -> bool {
        match self.elapsed_since(since) {
            None => true,
            Some((mono, wall)) => {
                mono >= max_age || wall >= max_age || wall.saturating_sub(mono) > sleep_gap
            }
        }
    }
}

/// The clocks the tunnel and the pool read. Tests inject one to simulate age and device sleep.
pub trait SvcClock: Send + Sync + 'static {
    fn now(&self) -> ClockReading;
}

/// The system clocks.
#[derive(Debug)]
pub struct SystemSvcClock {
    origin: Instant,
}

impl SystemSvcClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemSvcClock {
    fn default() -> Self {
        Self::new()
    }
}

impl SvcClock for SystemSvcClock {
    fn now(&self) -> ClockReading {
        ClockReading {
            mono: self.origin.elapsed(),
            wall: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default(),
        }
    }
}

/// Constant-time equality of two secrets. Their lengths are public (both sides are fixed-size encodings).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

/// A cancellation signal shared by clones. Cancelling it also cancels every linked child; it never resets.
#[derive(Clone, Default)]
pub struct Cancel(Arc<CancelInner>);

#[derive(Default)]
struct CancelInner {
    flag: AtomicBool,
    notify: Notify,
    children: Mutex<Vec<Weak<CancelInner>>>,
}

impl std::fmt::Debug for Cancel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cancel")
            .field("canceled", &self.is_canceled())
            .finish()
    }
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    /// A new signal cancelled with `self` (at once when `self` already is).
    pub fn child(&self) -> Cancel {
        let child = Cancel::new();
        child.link_to(self);
        child
    }

    /// Makes `self` a child of `parent`: cancelling `parent` cancels `self`.
    pub fn link_to(&self, parent: &Cancel) {
        {
            let mut children = lock(&parent.0.children);
            if !parent.is_canceled() {
                children.retain(|w| w.strong_count() > 0);
                children.push(Arc::downgrade(&self.0));
                return;
            }
        }
        self.cancel();
    }

    pub fn cancel(&self) {
        cancel_inner(&self.0);
    }

    pub fn is_canceled(&self) -> bool {
        self.0.flag.load(Ordering::Acquire)
    }

    /// Resolves once cancelled.
    pub async fn canceled(&self) {
        loop {
            let notified = self.0.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_canceled() {
                return;
            }
            notified.await;
        }
    }

    /// [Self::canceled] as an owned future (for poll-based bodies).
    pub fn canceled_owned(&self) -> BoxFuture<'static, ()> {
        let me = self.clone();
        Box::pin(async move { me.canceled().await })
    }
}

fn cancel_inner(inner: &Arc<CancelInner>) {
    // The flag is set under the children lock, so a concurrent `link_to` either sees it or is in the list taken here.
    let children = {
        let mut children = lock(&inner.children);
        if inner.flag.swap(true, Ordering::AcqRel) {
            return;
        }
        std::mem::take(&mut *children)
    };
    inner.notify.notify_waiters();
    for child in children {
        if let Some(c) = child.upgrade() {
            cancel_inner(&c);
        }
    }
}

/// Locks a mutex, taking it over when a panicking holder poisoned it (every critical section here leaves the state
/// consistent between statements).
pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `len` random bytes from the OS CSPRNG, base64url without padding.
pub(crate) fn random_token(len: usize) -> Option<zeroize::Zeroizing<String>> {
    let mut buf = zeroize::Zeroizing::new(vec![0u8; len]);
    crate::pen::identity::fill_random(&mut buf).ok()?;
    Some(zeroize::Zeroizing::new(
        crate::pen::identity::encode_b64url(&buf),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_by_age_sleep_or_backwards_clock() {
        let s = |mono: u64, wall: u64| ClockReading {
            mono: Duration::from_secs(mono),
            wall: Duration::from_secs(wall),
        };
        let max = Duration::from_secs(30);
        let gap = Duration::from_secs(2);
        assert!(!s(110, 1010).stale(s(100, 1000), max, gap));
        assert!(s(130, 1030).stale(s(100, 1000), max, gap), "monotonic age");
        assert!(s(105, 1040).stale(s(100, 1000), max, gap), "wall age");
        assert!(s(105, 1008).stale(s(100, 1000), max, gap), "3 s of sleep");
        assert!(
            !s(105, 1007).stale(s(100, 1000), max, gap),
            "2 s of drift is not a sleep"
        );
        assert!(
            s(105, 990).stale(s(100, 1000), max, gap),
            "wall clock went back"
        );
    }

    #[tokio::test]
    async fn cancel_reaches_children_and_late_children() {
        let parent = Cancel::new();
        let child = parent.child();
        let grand = child.child();
        let waiter = tokio::spawn({
            let g = grand.clone();
            async move { g.canceled().await }
        });
        parent.cancel();
        waiter.await.unwrap();
        assert!(child.is_canceled() && grand.is_canceled());
        assert!(
            parent.child().is_canceled(),
            "a child of a cancelled parent starts cancelled"
        );
    }

    #[test]
    fn ct_eq_compares_whole_secret() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"abcd"));
    }
}
