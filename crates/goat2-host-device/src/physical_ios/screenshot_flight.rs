//! One shared in-flight screenshot per device and audience. Operators and agents use separate maps.
//!
//! The sidebar, the picture-in-picture preview and agents poll `/screenshot` for the same
//! phone. Each capture is a daemon round trip of up to several seconds, so letting every request
//! queue behind a per-device mutex and capture again turned N pollers into N times the latency
//! and pushed callers past their fetch timeout. Here the first caller leads one bounded capture;
//! callers that arrive while it runs wait (bounded, capped in number) for the same result.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{
    Arc, Mutex as StdMutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use tokio::sync::watch;

use super::PhysicalIosError;

/// Longest a caller waits for another caller's capture before answering `device_busy`; below the
/// preview client's 10 s fetch abort so it gets a retryable answer instead of a dropped request.
pub(super) const SCREENSHOT_WAIT: Duration = Duration::from_secs(8);
/// Bound on one shared capture, daemon round trips included.
pub(super) const SCREENSHOT_CAPTURE_TIMEOUT: Duration = Duration::from_secs(9);
/// Callers that may wait on one device's capture at once; more answer `device_busy` at once.
pub(super) const MAX_SCREENSHOT_WAITERS: usize = 8;

type Shared = Result<Arc<super::PhysicalScreenshot>, PhysicalIosError>;

struct Flight {
    rx: watch::Receiver<Option<Shared>>,
    waiters: AtomicUsize,
}

pub(super) struct ScreenshotFlights {
    flights: StdMutex<HashMap<String, Arc<Flight>>>,
    wait: Duration,
    capture_timeout: Duration,
    max_waiters: usize,
}

enum Role {
    Lead(watch::Sender<Option<Shared>>, Arc<Flight>),
    Join(Arc<Flight>),
}

/// Removes the leader's map entry when its capture ends or its request is dropped, so the next
/// caller starts a fresh capture (waiters of a dropped leader retry and one of them leads).
struct LeadCleanup<'a> {
    flights: &'a StdMutex<HashMap<String, Arc<Flight>>>,
    id: &'a str,
    flight: &'a Arc<Flight>,
}

impl Drop for LeadCleanup<'_> {
    fn drop(&mut self) {
        let mut map = self.flights.lock().unwrap_or_else(|p| p.into_inner());
        if map
            .get(self.id)
            .is_some_and(|f| Arc::ptr_eq(f, self.flight))
        {
            map.remove(self.id);
        }
    }
}

struct WaiterSlot<'a>(&'a AtomicUsize);

impl Drop for WaiterSlot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Default for ScreenshotFlights {
    fn default() -> Self {
        Self::new(
            SCREENSHOT_WAIT,
            SCREENSHOT_CAPTURE_TIMEOUT,
            MAX_SCREENSHOT_WAITERS,
        )
    }
}

impl ScreenshotFlights {
    pub(super) fn new(wait: Duration, capture_timeout: Duration, max_waiters: usize) -> Self {
        Self {
            flights: StdMutex::new(HashMap::new()),
            wait,
            capture_timeout,
            max_waiters,
        }
    }

    /// Returns this device's screenshot, capturing with `capture` only when no capture is in
    /// flight. A capture that exceeds its bound is `timeout`; a waiter whose bound or slot runs
    /// out is `device_busy`. Neither ever reads as a lock state.
    pub(super) async fn run<F, Fut>(
        &self,
        id: &str,
        capture: F,
    ) -> Result<super::PhysicalScreenshot, PhysicalIosError>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<super::PhysicalScreenshot, PhysicalIosError>>,
    {
        let deadline = tokio::time::Instant::now() + self.wait;
        loop {
            let role = {
                let mut map = self.flights.lock().unwrap_or_else(|p| p.into_inner());
                match map.get(id) {
                    Some(flight) => Role::Join(flight.clone()),
                    None => {
                        let (tx, rx) = watch::channel(None);
                        let flight = Arc::new(Flight {
                            rx,
                            waiters: AtomicUsize::new(0),
                        });
                        map.insert(id.to_owned(), flight.clone());
                        Role::Lead(tx, flight)
                    }
                }
            };
            match role {
                Role::Lead(tx, flight) => {
                    let cleanup = LeadCleanup {
                        flights: &self.flights,
                        id,
                        flight: &flight,
                    };
                    let result: Shared =
                        match tokio::time::timeout(self.capture_timeout, capture()).await {
                            Ok(result) => result.map(Arc::new),
                            Err(_) => Err(PhysicalIosError::Timeout),
                        };
                    drop(cleanup);
                    tx.send_replace(Some(result.clone()));
                    return result.map(|png| png.as_ref().clone());
                }
                Role::Join(flight) => {
                    if flight.waiters.fetch_add(1, Ordering::AcqRel) >= self.max_waiters {
                        flight.waiters.fetch_sub(1, Ordering::AcqRel);
                        return Err(PhysicalIosError::DeviceBusy);
                    }
                    let _slot = WaiterSlot(&flight.waiters);
                    let mut rx = flight.rx.clone();
                    let outcome = tokio::time::timeout_at(deadline, async {
                        rx.wait_for(Option::is_some).await.map(|v| v.clone())
                    })
                    .await;
                    match outcome {
                        Err(_) => return Err(PhysicalIosError::DeviceBusy),
                        Ok(Ok(Some(result))) => return result.map(|png| png.as_ref().clone()),
                        // The leader's request was dropped before it answered: lead or join anew.
                        Ok(Ok(None) | Err(_)) => {
                            if tokio::time::Instant::now() >= deadline {
                                return Err(PhysicalIosError::DeviceBusy);
                            }
                        }
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn in_flight(&self, id: &str) -> bool {
        self.flights
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(id)
    }
}
