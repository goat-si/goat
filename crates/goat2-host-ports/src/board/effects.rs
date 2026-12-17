//! [BoardEffectHub]: the one [BoardEffects] the host's board service is built with. Host parts that
//! act on committed board changes (waking an actor, pushing a live delta to clients, mailbox
//! hand-offs) register a listener here at any time, so wiring a new consumer never changes how the
//! host opens.
//!
//! Notification is best effort. The hub does not replay a change committed before a listener
//! registered, nor one a listener panicked on. It runs after the store released the board, so two
//! changes committed at once on one board may reach listeners in either order. A listener that needs
//! order uses the event's `seq`; one that needs every change reconciles from the store: deliveries
//! and waiter wakes stay in [goat2_board::store::BoardStore::pending_deliveries] and
//! [goat2_board::store::BoardStore::pending_wakes] until the host confirms them, and a live view
//! re-reads the board after the last `seq` it showed.
//!
//! A listener that delivers board wakes to threads registers with [BoardEffectHub::register_wake_listener];
//! only such a listener lets a `board.wait` park ([BoardEffectHub::has_wake_listener]). A live view
//! (a WebSocket board subscription) or an outbox nudger registers with [BoardEffectHub::register]: it
//! hears every change but wakes nobody, so it never makes a parked waiter look wakeable.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use goat2_board::store::{PostOutcome, TombstoneOutcome};
use goat2_contracts::{BoardDeliveryReceipt, BoardId};

use super::BoardEffects;

/// Names one registered listener, to remove it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoardEffectListenerId(u64);

/// One registered listener: its id, whether it delivers board wakes, and the listener.
type Listeners = Vec<(BoardEffectListenerId, bool, Arc<dyn BoardEffects>)>;

/// Fans each committed board change out to every registered listener, in registration order.
#[derive(Default)]
pub struct BoardEffectHub {
    listeners: RwLock<Listeners>,
    next_id: AtomicU64,
    // At most one timer entry per board, even when a member repeatedly replaces a wait.
    deadlines: Mutex<HashMap<BoardId, (u64, bool)>>,
    changed: tokio::sync::Notify,
}

impl BoardEffectHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a listener. It hears changes whose notification starts after it registered (best
    /// effort; see the module docs for how a consumer reconciles). It does not count as a wake
    /// listener ([Self::has_wake_listener]).
    pub fn register(&self, listener: Arc<dyn BoardEffects>) -> BoardEffectListenerId {
        self.add(false, listener)
    }

    /// Adds a listener that delivers board wakes to threads (the actor-wake lane). While one is
    /// registered, [Self::has_wake_listener] is true and a `board.wait` may park.
    pub fn register_wake_listener(&self, listener: Arc<dyn BoardEffects>) -> BoardEffectListenerId {
        self.add(true, listener)
    }

    fn add(&self, wakes: bool, listener: Arc<dyn BoardEffects>) -> BoardEffectListenerId {
        let id = BoardEffectListenerId(self.next_id.fetch_add(1, Ordering::Relaxed));
        self.listeners
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, wakes, listener));
        id
    }

    /// Removes a listener; false when it was not registered.
    pub fn unregister(&self, id: BoardEffectListenerId) -> bool {
        let mut listeners = self
            .listeners
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let before = listeners.len();
        listeners.retain(|(listener_id, _, _)| *listener_id != id);
        listeners.len() != before
    }

    /// A live import needs the same reconciliation as startup. Preserve that request
    /// when an ordinary timer or retry also arrives for this board.
    pub fn schedule_check(&self, board_id: &BoardId, at_ms: u64, recover: bool) {
        self.deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(board_id.clone())
            .and_modify(|(at, pending)| {
                *at = (*at).min(at_ms);
                *pending |= recover;
            })
            .or_insert((at_ms, recover));
        self.changed.notify_one();
    }

    /// Only the actor wake task consumes this queue. A concurrent park can move the
    /// alarm earlier. A stale alarm merely causes a fresh check under the board lock.
    pub async fn next_due_board(&self) -> (BoardId, bool) {
        loop {
            let delay = {
                let mut deadlines = self
                    .deadlines
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let now = crate::thread_rules::now_ms().max(0) as u64;
                let first = deadlines.iter().min_by_key(|(_, (at, _))| *at);
                match first {
                    Some((board, &(at, recover))) if at <= now => {
                        let board = board.clone();
                        deadlines.remove(&board);
                        return (board, recover);
                    }
                    Some((_, (at, _))) => Some(Duration::from_millis(at - now)),
                    None => None,
                }
            };
            if let Some(delay) = delay {
                tokio::select! {
                    _ = self.changed.notified() => {},
                    _ = tokio::time::sleep(delay) => {},
                }
            } else {
                self.changed.notified().await;
            }
        }
    }

    /// Every registered listener, wake listeners and live views alike.
    pub fn listener_count(&self) -> usize {
        self.listeners
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Whether a listener that delivers board wakes is registered: the gate for parking a
    /// `board.wait`. A live view alone never makes this true.
    pub fn has_wake_listener(&self) -> bool {
        self.listeners
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(_, wakes, _)| *wakes)
    }

    /// Takes every wake listener off the hub and answers how many there were (tests: a host whose
    /// wake delivery is not running, with its live views still listening).
    #[cfg(any(test, feature = "test-support"))]
    pub fn take_wake_listeners(&self) -> usize {
        let mut listeners = self
            .listeners
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let before = listeners.len();
        listeners.retain(|(_, wakes, _)| !*wakes);
        before - listeners.len()
    }

    /// Calls `each` for every listener, outside the lock (a listener may register or unregister), and
    /// keeps going when one panics.
    fn each(&self, effect: &'static str, each: impl Fn(&dyn BoardEffects)) {
        let listeners: Vec<Arc<dyn BoardEffects>> = self
            .listeners
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(_, _, listener)| Arc::clone(listener))
            .collect();
        for listener in listeners {
            if catch_unwind(AssertUnwindSafe(|| each(listener.as_ref()))).is_err() {
                tracing::error!(
                    effect,
                    "board effect listener panicked; it must reconcile from the board"
                );
            }
        }
    }
}

impl BoardEffects for BoardEffectHub {
    fn channels_changed(&self, board_id: &BoardId) {
        self.each("channel", |listener| listener.channels_changed(board_id));
    }

    fn receipt_committed(&self, board_id: &BoardId, receipt: &BoardDeliveryReceipt) {
        self.each("receipt", |listener| {
            listener.receipt_committed(board_id, receipt)
        });
    }

    fn waiter_parked(&self, board_id: &BoardId, expires_at_ms: u64) {
        self.schedule_check(board_id, expires_at_ms, false);
    }

    fn post_committed(&self, board_id: &BoardId, outcome: &PostOutcome) {
        self.each("post", |listener| {
            listener.post_committed(board_id, outcome)
        });
    }

    fn tombstoned(&self, board_id: &BoardId, outcome: &TombstoneOutcome) {
        self.each("tombstone", |listener| {
            listener.tombstoned(board_id, outcome)
        });
    }
}
