//! One step at a time per session. A start and every control hold the session's turn, so no message is sent after a stop.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;

/// How long a step waits for the one before it.
const WAIT: Duration = Duration::from_secs(8);

#[derive(Default)]
struct Gate {
    lock: Arc<tokio::sync::Mutex<()>>,
    /// Steps that end work and have arrived so far, also those that gave up waiting.
    halts: AtomicU64,
}

/// The sessions that have a step now.
#[derive(Default)]
pub(super) struct Turns(Mutex<HashMap<String, Arc<Gate>>>);

/// The right to act on a session. Held until every clone is dropped.
#[derive(Clone)]
pub struct Turn {
    gate: Arc<Gate>,
    halts: u64,
    _held: Arc<OwnedMutexGuard<()>>,
}

impl Turn {
    /// Whether a person asked to end the session's work after this step arrived.
    pub fn halted(&self) -> bool {
        self.gate.halts.load(Ordering::SeqCst) != self.halts
    }
}

impl Turns {
    fn gate(&self, id: &str) -> Arc<Gate> {
        let mut gates = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        gates.retain(|_, gate| Arc::strong_count(gate) > 1);
        Arc::clone(gates.entry(id.to_owned()).or_default())
    }

    /// Waits for the session's turn. halts: this step ends the session's work, so the step before it sends nothing more. None when the
    /// step before it takes too long.
    pub(super) async fn enter(&self, id: &str, halts: bool) -> Option<Turn> {
        let gate = self.gate(id);
        let seen = if halts {
            gate.halts.fetch_add(1, Ordering::SeqCst) + 1
        } else {
            gate.halts.load(Ordering::SeqCst)
        };
        let held = tokio::time::timeout(WAIT, Arc::clone(&gate.lock).lock_owned())
            .await
            .ok()?;
        Some(Turn {
            gate,
            halts: seen,
            _held: Arc::new(held),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_step_waits_for_the_one_before_it_and_not_forever() {
        let turns = Turns::default();
        let first = turns.enter("a", false).await.unwrap();
        assert!(turns.enter("a", true).await.is_none());
        // The stop gave up, and the step before it still knows.
        assert!(first.halted());
        assert!(turns.enter("b", false).await.is_some());
        let task = first.clone();
        drop(first);
        assert!(turns.enter("a", false).await.is_none());
        drop(task);
        let next = turns.enter("a", false).await.unwrap();
        assert!(!next.halted());
    }

    #[tokio::test(start_paused = true)]
    async fn sessions_without_a_step_are_forgotten() {
        let turns = Turns::default();
        for id in 0..100 {
            drop(turns.enter(&id.to_string(), false).await);
        }
        assert_eq!(turns.0.lock().unwrap().len(), 1);
    }
}
