//! Seam for the bounded permission probes (PR-074 RED): the inherited behavior, unbounded. Each
//! call starts its own probe and waits for it however long it takes. The next commit bounds it.

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// The bounds one kind of probe runs under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Deadlines {
    pub soft: Duration,
    pub hard: Duration,
    pub late_result_ttl: Duration,
}

/// What one caller got from a [ProbeSlot].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Bounded<T> {
    Ready(T),
    Pending { waited: Duration },
    TimedOut { after: Duration },
}

pub(crate) struct ProbeSlot<T> {
    started: Arc<Mutex<u64>>,
    _value: std::marker::PhantomData<fn() -> T>,
}

impl<T> Clone for ProbeSlot<T> {
    fn clone(&self) -> Self {
        Self {
            started: Arc::clone(&self.started),
            _value: std::marker::PhantomData,
        }
    }
}

impl<T> Default for ProbeSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ProbeSlot<T> {
    pub(crate) fn new() -> Self {
        Self {
            started: Arc::new(Mutex::new(0)),
            _value: std::marker::PhantomData,
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        true
    }

    pub(crate) fn started_probes(&self) -> u64 {
        *self.started.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T: Clone + Send + Sync + 'static> ProbeSlot<T> {
    pub(crate) async fn run<F, Fut>(
        &self,
        deadlines: Deadlines,
        wait: Duration,
        start: F,
    ) -> Bounded<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T> + Send + 'static,
    {
        let _ = (deadlines, wait);
        *self.started.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Bounded::Ready(start().await)
    }

    #[cfg(test)]
    pub(crate) async fn settled(&self) {}
}

#[cfg(test)]
#[path = "bounded_tests.rs"]
mod tests;
