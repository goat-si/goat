//! Go's `context.Context` as the login client and the account loops use it: a deadline and cancellation, with Go's
//! `Err` (the first cause wins) and `WithoutCancel`.
//!
//! Owner: lane P2-G (account), part `local`.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::{BoxFuture, FutureExt, select_all};
use tokio::sync::Notify;
use tokio::time::Instant;

/// `context.Canceled` and `context.DeadlineExceeded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtxError {
    Canceled,
    DeadlineExceeded,
}

impl fmt::Display for CtxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CtxError::Canceled => "context canceled",
            CtxError::DeadlineExceeded => "context deadline exceeded",
        })
    }
}

impl std::error::Error for CtxError {}

#[derive(Debug, Default)]
struct Flag {
    set: AtomicBool,
    at: Mutex<Option<Instant>>,
    notify: Notify,
}

/// The cancel function of [`Ctx::with_cancel`]: cancels that context and every context made from it.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<Flag>);

impl Cancel {
    /// Cancels (the first call counts; later ones do nothing).
    pub fn cancel(&self) {
        let mut at = self.0.at.lock().unwrap_or_else(|e| e.into_inner());
        if at.is_none() {
            *at = Some(Instant::now());
            self.0.set.store(true, Ordering::SeqCst);
        }
        drop(at);
        self.0.notify.notify_waiters();
    }

    /// Whether [`Cancel::cancel`] ran.
    pub fn is_cancelled(&self) -> bool {
        self.0.set.load(Ordering::SeqCst)
    }

    fn cancelled_at(&self) -> Option<Instant> {
        *self.0.at.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn wait(self) {
        loop {
            let n = self.0.notify.notified();
            tokio::pin!(n);
            n.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            n.await;
        }
    }
}

/// A context: no deadline and no cancel is `context.Background()`.
#[derive(Debug, Clone, Default)]
pub struct Ctx {
    deadline: Option<Instant>,
    cancels: Vec<Cancel>,
}

impl Ctx {
    /// `context.Background()`.
    pub fn background() -> Self {
        Ctx::default()
    }

    /// `context.WithTimeout(ctx, d)` (an earlier parent deadline stays).
    pub fn with_timeout(&self, d: Duration) -> Self {
        self.with_deadline(Instant::now() + d)
    }

    /// `context.WithDeadline(ctx, at)`.
    pub fn with_deadline(&self, at: Instant) -> Self {
        Ctx {
            deadline: Some(self.deadline.map_or(at, |d| d.min(at))),
            cancels: self.cancels.clone(),
        }
    }

    /// `context.WithCancel(ctx)`.
    pub fn with_cancel(&self) -> (Self, Cancel) {
        let c = Cancel::default();
        let mut cancels = self.cancels.clone();
        cancels.push(c.clone());
        (
            Ctx {
                deadline: self.deadline,
                cancels,
            },
            c,
        )
    }

    /// `context.WithoutCancel(ctx)`: neither the parent's deadline nor its cancel reaches it.
    pub fn without_cancel(&self) -> Self {
        Ctx::default()
    }

    /// The parent's cancels only, with `deadline` as its own deadline: Go's `pollOnce` context (`WithTimeout` of
    /// `WithoutCancel`, then cancelled by an `AfterFunc` only when the parent was cancelled, not when it timed out).
    pub fn cancels_only(&self, deadline: Instant) -> Self {
        Ctx {
            deadline: Some(deadline),
            cancels: self.cancels.clone(),
        }
    }

    /// `ctx.Deadline()`.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// `ctx.Err()`: the cause that came first, or none while the context is live.
    pub fn err(&self) -> Option<CtxError> {
        let now = Instant::now();
        let cancelled = self.cancels.iter().filter_map(Cancel::cancelled_at).min();
        let expired = self.deadline.filter(|d| *d <= now);
        match (cancelled, expired) {
            (Some(c), Some(d)) if d <= c => Some(CtxError::DeadlineExceeded),
            (Some(_), _) => Some(CtxError::Canceled),
            (None, Some(_)) => Some(CtxError::DeadlineExceeded),
            (None, None) => None,
        }
    }

    /// `<-ctx.Done()` and then `ctx.Err()`.
    pub async fn done(&self) -> CtxError {
        if let Some(e) = self.err() {
            return e;
        }
        let mut waits: Vec<BoxFuture<'static, ()>> = self
            .cancels
            .iter()
            .map(|c| c.clone().wait().boxed())
            .collect();
        if let Some(d) = self.deadline {
            waits.push(tokio::time::sleep_until(d).boxed());
        }
        if waits.is_empty() {
            std::future::pending::<()>().await;
        }
        select_all(waits).await;
        self.err().unwrap_or(CtxError::Canceled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn first_cause_wins_and_children_follow_parents() {
        let bg = Ctx::background();
        assert_eq!(bg.err(), None);
        let (parent, cancel) = bg.with_cancel();
        let child = parent.with_timeout(Duration::from_secs(5));
        tokio::time::advance(Duration::from_secs(6)).await;
        assert_eq!(child.err(), Some(CtxError::DeadlineExceeded));
        cancel.cancel();
        assert_eq!(child.err(), Some(CtxError::DeadlineExceeded));
        assert_eq!(parent.err(), Some(CtxError::Canceled));
        assert_eq!(parent.done().await, CtxError::Canceled);
        // pollOnce: the parent's deadline does not reach the poll, its cancel does.
        let (p, c) = Ctx::background()
            .with_timeout(Duration::from_secs(1))
            .with_cancel();
        let poll = p.cancels_only(Instant::now() + Duration::from_secs(30));
        tokio::time::advance(Duration::from_secs(2)).await;
        assert_eq!(p.err(), Some(CtxError::DeadlineExceeded));
        assert_eq!(poll.err(), None);
        c.cancel();
        assert_eq!(poll.done().await, CtxError::Canceled);
        assert_eq!(p.without_cancel().err(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn done_waits_for_the_deadline() {
        let ctx = Ctx::background().with_timeout(Duration::from_secs(3));
        let start = Instant::now();
        assert_eq!(ctx.done().await, CtxError::DeadlineExceeded);
        assert_eq!(start.elapsed(), Duration::from_secs(3));
        assert_eq!(CtxError::Canceled.to_string(), "context canceled");
    }
}
