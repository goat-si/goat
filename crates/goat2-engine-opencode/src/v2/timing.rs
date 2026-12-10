//! Bounded waits and cancellation for the OpenCode 2 session.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/timing.ts:1-20`. JavaScript's
//! `AbortController` / `AbortSignal` become [Signal] (a one-way latch any number of tasks can wait
//! on); the session's injectable `OpenCode2Delay` becomes [Delay], so tests can hold or shorten the
//! timers the TypeScript session ran through `this.timer` (reconnect backoff, settlement, MCP
//! readiness, child-stop polling, instruction replacement). [bounded] keeps real tokio timers, as the
//! TypeScript `bounded` kept real `setTimeout`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

/// A wait or an operation ended because its signal fired or its bound passed (the TS
/// "OpenCode 2 operation cancelled or timed out" rejection).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Cancelled;

/// A one-way abort latch (`AbortController` and its `signal`). Clones share the latch.
#[derive(Clone)]
pub(super) struct Signal(Arc<watch::Sender<bool>>);

impl std::fmt::Debug for Signal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Signal").field(&self.aborted()).finish()
    }
}

impl Default for Signal {
    fn default() -> Self {
        Self::new()
    }
}

impl Signal {
    pub(super) fn new() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }

    /// Fire the latch (idempotent).
    pub(super) fn abort(&self) {
        self.0.send_replace(true);
    }

    pub(super) fn aborted(&self) -> bool {
        *self.0.borrow()
    }

    /// Whether `other` is this same latch (the TS compared controllers by identity).
    pub(super) fn same(&self, other: &Signal) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Resolves once the latch fired (at once when it already has).
    pub(super) async fn cancelled(&self) {
        let mut receiver = self.0.subscribe();
        // The sender lives in self, so wait_for only ends when the latch fires.
        let _ = receiver.wait_for(|fired| *fired).await;
    }

    /// Run `work` until it ends or this signal fires.
    pub(super) async fn guard<T>(&self, work: impl Future<Output = T>) -> Result<T, Cancelled> {
        if self.aborted() {
            return Err(Cancelled);
        }
        tokio::select! {
            value = work => Ok(value),
            _ = self.cancelled() => Err(Cancelled),
        }
    }
}

/// A future the session's timer returns.
pub(super) type DelayFuture = Pin<Box<dyn Future<Output = Result<(), Cancelled>> + Send>>;

/// The session's injectable timer (`OpenCode2Delay`): resolves after the duration, or fails with
/// [Cancelled] as soon as the signal fires.
pub(super) type Delay = Arc<dyn Fn(Duration, Signal) -> DelayFuture + Send + Sync>;

/// The real timer (`timing.ts:3-7` `delay`).
pub(super) fn delay() -> Delay {
    Arc::new(|duration, signal| {
        Box::pin(async move { signal.guard(tokio::time::sleep(duration)).await })
    })
}

/// Run `run` with a signal that fires when `parent` fires or `bound` passes, and fail with
/// [Cancelled] at that moment (`timing.ts:8-19` `bounded`). Dropping the operation's future aborts
/// its request, as aborting the TS signal aborted the fetch.
pub(super) async fn bounded<T, F, Fut>(
    bound: Duration,
    parent: Option<&Signal>,
    run: F,
) -> Result<T, Cancelled>
where
    F: FnOnce(Signal) -> Fut,
    Fut: Future<Output = T>,
{
    let signal = Signal::new();
    if parent.is_some_and(Signal::aborted) {
        signal.abort();
        return Err(Cancelled);
    }
    let work = run(signal.clone());
    let parent_fired = async {
        match parent {
            Some(parent) => parent.cancelled().await,
            None => std::future::pending().await,
        }
    };
    let result = tokio::select! {
        value = work => Ok(value),
        _ = tokio::time::sleep(bound) => Err(Cancelled),
        _ = parent_fired => Err(Cancelled),
    };
    signal.abort();
    result
}

#[cfg(test)]
#[path = "timing_tests.rs"]
mod tests;
