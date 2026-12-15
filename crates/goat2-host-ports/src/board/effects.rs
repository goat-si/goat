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

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use goat2_board::store::{PostOutcome, TombstoneOutcome};
use goat2_contracts::BoardId;

use super::BoardEffects;

/// Names one registered listener, to remove it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BoardEffectListenerId(u64);

type Listeners = Vec<(BoardEffectListenerId, Arc<dyn BoardEffects>)>;

/// Fans each committed board change out to every registered listener, in registration order.
#[derive(Default)]
pub struct BoardEffectHub {
    listeners: RwLock<Listeners>,
    next_id: AtomicU64,
}

impl BoardEffectHub {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a listener. It hears changes whose notification starts after it registered (best
    /// effort; see the module docs for how a consumer reconciles).
    pub fn register(&self, listener: Arc<dyn BoardEffects>) -> BoardEffectListenerId {
        let id = BoardEffectListenerId(self.next_id.fetch_add(1, Ordering::Relaxed));
        self.listeners
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, listener));
        id
    }

    /// Removes a listener; false when it was not registered.
    pub fn unregister(&self, id: BoardEffectListenerId) -> bool {
        let mut listeners = self
            .listeners
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let before = listeners.len();
        listeners.retain(|(listener_id, _)| *listener_id != id);
        listeners.len() != before
    }

    pub fn listener_count(&self) -> usize {
        self.listeners
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Calls `each` for every listener, outside the lock (a listener may register or unregister), and
    /// keeps going when one panics.
    fn each(&self, effect: &'static str, each: impl Fn(&dyn BoardEffects)) {
        let listeners: Vec<Arc<dyn BoardEffects>> = self
            .listeners
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(_, listener)| Arc::clone(listener))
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
