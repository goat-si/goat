//! Live cards from the store to `cards_tx`, in cardSeq order (moved from goat2-host-core, host free).
//!
//! The store numbers cards (cardSeq) and tells its card subscribers under one shared lock, so its
//! card channel is in cardSeq order across threads. A send from `Host::publish` after the store
//! call returned was not: that ran under a per-thread lock only, and thread B's card 11 could reach
//! `cards_tx` before thread A's card 10. A subscriber takes a card's cardSeq as its new cursor, so
//! one that got 11 and then lost 10 never got 10 back. One forwarder thread per host relays the
//! store's channel instead; it is the only source of `Changed` and `Removed` on `cards_tx`.
//!
//! The store drops a subscriber whose channel is full. The forwarder then subscribes again from
//! the last cardSeq it relayed and relays the cards changed since (latest card per thread, in
//! cardSeq order) before the live ones. When that read is a reset (a thread was deleted in the
//! gap: no tombstones), it sends [CardUpdate::Reset] and every subscriber starts over from the
//! store, as after its own lag.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Weak};

use goat2_contracts::CardCursor;
use tokio::sync::broadcast;

use crate::api::CardUpdate;
use crate::store::{StoreCardUpdate, ThreadStore};

/// The host's handle on its forwarder thread.
#[derive(Default)]
pub struct CardForward {
    /// Set to stop the forwarder; dropped with the host, which stops it too.
    stop: Arc<AtomicBool>,
    /// Test hook: while held for writing, the forwarder holds the next card it received and
    /// reads no more, so the store's channel fills up.
    #[cfg(any(test, feature = "test-support"))]
    pub pause: Arc<std::sync::RwLock<()>>,
}

impl CardForward {
    /// Marks the forwarder stopped so no later update is relayed; the thread parks with zero
    /// periodic wakeups until the store drops its card channel on host shutdown.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Subscribe to the store's cards now and relay every later one on a thread of its own. The
    /// thread holds nothing of the host but weak references: it ends when the host stops it or
    /// is dropped.
    pub fn spawn(&self, store: &Arc<dyn ThreadStore>, tx: broadcast::Sender<CardUpdate>) {
        let (read, rx) = store.subscribe_cards(None);
        let relay = Relay {
            store: Arc::downgrade(store),
            tx,
            cursor: read.cursor,
            stop: Arc::downgrade(&self.stop),
            #[cfg(any(test, feature = "test-support"))]
            pause: self.pause.clone(),
        };
        std::thread::Builder::new()
            .name("goat2-cards-forward".into())
            .spawn(move || relay.run(rx))
            .expect("spawn the cards forwarder");
    }
}

struct Relay {
    store: Weak<dyn ThreadStore>,
    tx: broadcast::Sender<CardUpdate>,
    /// The last cardSeq relayed (or covered when the forwarder subscribed).
    cursor: CardCursor,
    stop: Weak<AtomicBool>,
    #[cfg(any(test, feature = "test-support"))]
    pause: Arc<std::sync::RwLock<()>>,
}

impl Relay {
    fn stopped(&self) -> bool {
        self.stop
            .upgrade()
            .is_none_or(|stop| stop.load(Ordering::SeqCst))
    }

    fn run(mut self, mut rx: Receiver<StoreCardUpdate>) {
        // Block directly in `recv()` with zero timeout polling (0 Hz while idle). When the host
        // stops or drops, the store drops its subscriber senders, immediately returning `Err`.
        loop {
            match rx.recv() {
                Ok(update) => {
                    if self.stopped() {
                        return;
                    }
                    #[cfg(any(test, feature = "test-support"))]
                    let pause = self.pause.clone();
                    #[cfg(any(test, feature = "test-support"))]
                    let _paused = pause.read().unwrap_or_else(|p| p.into_inner());
                    if self.stopped() {
                        return;
                    }
                    self.relay(update);
                }
                // The store dropped the channel (it was full) or is gone. Every card before the
                // drop was received above: the channel hands out what it holds first.
                Err(_) => {
                    if self.stopped() {
                        return;
                    }
                    let Some(store) = self.store.upgrade() else {
                        return;
                    };
                    let (read, next) = store.subscribe_cards(Some(&self.cursor));
                    drop(store);
                    rx = next;
                    match read.reset {
                        None => {
                            for card in read.cards {
                                if self.stopped() {
                                    return;
                                }
                                self.relay(StoreCardUpdate::Changed(Box::new(card)));
                            }
                        }
                        Some(reason) => {
                            tracing::warn!(?reason, "cards forwarder fell behind across a reset");
                            let _ = self.tx.send(CardUpdate::Reset(reason));
                        }
                    }
                    self.cursor = read.cursor;
                }
            }
        }
    }

    fn relay(&mut self, update: StoreCardUpdate) {
        let update = match update {
            StoreCardUpdate::Changed(card) => {
                self.cursor.card_seq = card.card_seq;
                CardUpdate::Changed(Arc::new(*card))
            }
            StoreCardUpdate::Removed {
                thread_id,
                card_seq,
            } => {
                self.cursor.card_seq = card_seq;
                CardUpdate::Removed {
                    thread_id,
                    card_seq,
                }
            }
        };
        let _ = self.tx.send(update);
    }
}
