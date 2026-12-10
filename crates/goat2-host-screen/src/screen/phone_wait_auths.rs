//! The `phone.waitAuth` handoffs a phone engine holds open right now, published for the host.
//!
//! The host turns each entry into a thread request (`handoff` with a phone target) so the wait
//! shows in the thread's dock, the inbox and the needs-you count, and closes that request when the
//! entry goes away. An entry lives exactly as long as the engine's handoff: it is added after GOAT
//! released its input session and removed by [WaitAuthSlot]'s `Drop` on every way out (proven
//! unlock, timeout, a cancelled or stopped cell, a refused resume).

use goat2_contracts::{RunId, ThreadId};
use tokio::sync::watch;

/// One open `phone.waitAuth` handoff. Holds no resume token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivePhoneWaitAuth {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    /// The device id on this host (UDID or serial).
    pub device_id: String,
    /// The engine's own id for this handoff; unique per handoff.
    pub challenge_id: String,
    /// The agent's one-line reason (1 to 200 characters, no control characters).
    pub reason: String,
}

/// The open handoffs of one engine, as a watch channel the host subscribes to.
#[derive(Debug)]
pub struct PhoneWaitAuthBoard {
    tx: watch::Sender<Vec<ActivePhoneWaitAuth>>,
}

impl Default for PhoneWaitAuthBoard {
    fn default() -> Self {
        Self {
            tx: watch::Sender::new(Vec::new()),
        }
    }
}

impl PhoneWaitAuthBoard {
    /// Subscribes to the open handoffs (the current list is marked seen).
    pub fn subscribe(&self) -> watch::Receiver<Vec<ActivePhoneWaitAuth>> {
        self.tx.subscribe()
    }

    /// Adds `entry` until the returned slot is dropped.
    pub fn open(&self, entry: ActivePhoneWaitAuth) -> WaitAuthSlot {
        let challenge_id = entry.challenge_id.clone();
        self.tx.send_modify(|open| {
            open.retain(|e| e.challenge_id != challenge_id);
            open.push(entry);
        });
        WaitAuthSlot {
            tx: self.tx.clone(),
            challenge_id,
        }
    }
}

/// Keeps one entry on a [PhoneWaitAuthBoard]; dropping it removes the entry.
#[derive(Debug)]
pub struct WaitAuthSlot {
    tx: watch::Sender<Vec<ActivePhoneWaitAuth>>,
    challenge_id: String,
}

impl Drop for WaitAuthSlot {
    fn drop(&mut self) {
        let id = &self.challenge_id;
        self.tx.send_if_modified(|open| {
            let before = open.len();
            open.retain(|e| &e.challenge_id != id);
            open.len() != before
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(challenge: &str) -> ActivePhoneWaitAuth {
        ActivePhoneWaitAuth {
            thread_id: ThreadId::new("thr-1"),
            run_id: RunId::new("run-1"),
            device_id: "00008110-001A".to_owned(),
            challenge_id: challenge.to_owned(),
            reason: "Unlock to open Settings".to_owned(),
        }
    }

    #[test]
    fn a_slot_publishes_its_entry_until_it_is_dropped() {
        let board = PhoneWaitAuthBoard::default();
        let mut rx = board.subscribe();
        let first = board.open(entry("c1"));
        let second = board.open(entry("c2"));
        assert!(rx.has_changed().unwrap());
        assert_eq!(
            rx.borrow_and_update()
                .iter()
                .map(|e| e.challenge_id.as_str())
                .collect::<Vec<_>>(),
            ["c1", "c2"]
        );
        drop(first);
        assert_eq!(rx.borrow_and_update().len(), 1);
        drop(second);
        assert!(rx.borrow_and_update().is_empty());
    }
}
