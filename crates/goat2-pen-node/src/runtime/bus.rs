//! The daemon's event bus: what lanes P2-B to P2-F react to without holding any of the core's locks.
//!
//! Events are sent after the change they announce is visible through [`Core`] (view, relay board, fail-closed
//! state) and after every core lock is released. They are notifications, never the enforcement: a session or
//! listener that must stop on a revoke or on the D7a fail-closed state registers with the admission gate
//! ([`Core::admit`]), which closes it synchronously before the event goes out. A subscriber that falls more than
//! [`BUS_CAPACITY`] events behind gets `RecvError::Lagged` and resyncs from `Core` (view, relay states,
//! `Core::fail_closed`). The stop reason has its own `watch` channel, so a task waits for shutdown without a
//! subscription and never misses it.
//!
//! Owner: lane P2-A (runtime + control). Ports `d.stopCh`, `d.reach` and the callbacks of
//! `pen/internal/daemon/daemon.go` (`onMerged`, `viewChanged`, `publishRelaysLocked`, `Stop`).
//!
//! [`Core`]: super::Core
//! [`Core::admit`]: super::Core::admit

use tokio::sync::{broadcast, watch};

/// How many events a subscriber may fall behind before it lags.
pub const BUS_CAPACITY: usize = 256;

/// Why the daemon stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    /// Op `stop` (it wrote the `down` marker first).
    Stopped,
    /// The Rust-only op `impl.yield` (no `down` marker: the default host's rollback).
    Yielded,
    /// The node left its mesh (P2-B's `leave`).
    Left,
    /// SIGINT, SIGTERM or the embedder's shutdown future.
    Signal,
}

/// One change on the node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A new view was published (watch line and snapshot already sent, doomed sessions already closed);
    /// `generation` is the snapshot generation after it.
    ViewChanged { generation: u64 },
    /// The new view revoked these node ids.
    Revoked { node_ids: Vec<String> },
    /// The relay board changed (slots, states or the halt reason).
    LinkChanged,
    /// The node entered the D7a fail-closed state (admission already closed).
    FailClosed { reason: String },
    /// The daemon is stopping.
    Shutdown { reason: StopReason },
}

/// The bus and the stop signal.
#[derive(Debug)]
pub struct Bus {
    events: broadcast::Sender<Event>,
    stop: watch::Sender<Option<StopReason>>,
}

impl Default for Bus {
    fn default() -> Self {
        Bus {
            events: broadcast::channel(BUS_CAPACITY).0,
            stop: watch::channel(None).0,
        }
    }
}

impl Bus {
    /// A new subscription; it sees events sent after this call.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Sends `event` to every subscriber (none is fine).
    pub fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// A handle that resolves once the daemon is told to stop.
    pub fn stop_signal(&self) -> StopSignal {
        StopSignal(self.stop.subscribe())
    }

    /// The reason the daemon was told to stop, if it was.
    pub fn stop_reason(&self) -> Option<StopReason> {
        self.stop.borrow().clone()
    }

    /// Records the first stop request (later ones are ignored, as Go's `stopOnce`); true when this call stopped it.
    pub(crate) fn request_stop(&self, reason: StopReason) -> bool {
        let mut first = false;
        self.stop.send_if_modified(|cur| {
            if cur.is_none() {
                *cur = Some(reason.clone());
                first = true;
            }
            first
        });
        if first {
            self.emit(Event::Shutdown { reason });
        }
        first
    }
}

/// Resolves once the daemon is told to stop.
#[derive(Debug, Clone)]
pub struct StopSignal(watch::Receiver<Option<StopReason>>);

impl StopSignal {
    /// Waits for the stop request and returns its reason.
    pub async fn stopped(&mut self) -> StopReason {
        loop {
            if let Some(r) = self.0.borrow_and_update().clone() {
                return r;
            }
            if self.0.changed().await.is_err() {
                return StopReason::Signal;
            }
        }
    }

    /// Whether the daemon was told to stop.
    pub fn is_stopped(&self) -> bool {
        self.0.borrow().is_some()
    }
}

