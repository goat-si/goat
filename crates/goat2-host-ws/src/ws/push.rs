//! The push budget on a UI or phone connection (capability [goat2_contracts::PUSH_CAPABILITY]; lane
//! goat2_perf_host_push, docs/lanes/goat2_perf_host_push.md).
//!
//! [PushPolicy] is the connection's `set_push` and the threads it has open (`subscribe_thread`);
//! [HeldCards] is what one cards subscription holds back under it. A connection that never sends
//! `set_push` holds nothing: every frame goes out as before.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{CARDS_CHANGED_MAX, HostFrame, ThreadCard, ThreadId};

use super::{Tx, send, send_text};

/// A card on a cards subscription: the machine (None for this host) and the thread.
pub(super) type CardKey = (Option<String>, ThreadId);

pub(super) fn key_of(card: &ThreadCard) -> CardKey {
    (
        card.machine.as_ref().map(|m| m.node_id.clone()),
        card.id.clone(),
    )
}

/// One connection's push policy.
#[derive(Default)]
pub(super) struct PushPolicy {
    coalesce_ms: AtomicU32,
    /// Threads the connection has a `subscribe_thread` for, with how many.
    focus: Mutex<HashMap<CardKey, usize>>,
}

impl PushPolicy {
    pub(super) fn set(&self, coalesce_ms: u32) {
        self.coalesce_ms.store(coalesce_ms, Ordering::SeqCst);
    }

    /// How long a frame may be held; None: coalescing is off.
    pub(super) fn window(&self) -> Option<Duration> {
        match self.coalesce_ms.load(Ordering::SeqCst) {
            0 => None,
            ms => Some(Duration::from_millis(u64::from(ms))),
        }
    }

    pub(super) fn focused(&self, key: &CardKey) -> bool {
        self.focus
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(key)
    }

    /// The connection has this thread open until the guard drops (the subscription ends).
    pub(super) fn focus(self: &Arc<Self>, key: CardKey) -> FocusGuard {
        *self
            .focus
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(key.clone())
            .or_default() += 1;
        FocusGuard {
            policy: self.clone(),
            key,
        }
    }

    /// Whether a card frame for this card is held now.
    pub(super) fn holds(&self, key: &CardKey) -> bool {
        self.window().is_some() && !self.focused(key)
    }

    /// A snapshot feed's pause after a frame: the latest value goes out at most once per window.
    pub(super) async fn pace(&self) {
        if let Some(window) = self.window() {
            tokio::time::sleep(window).await;
        }
    }
}

pub(super) struct FocusGuard {
    policy: Arc<PushPolicy>,
    key: CardKey,
}

impl Drop for FocusGuard {
    fn drop(&mut self) {
        let mut focus = self.policy.focus.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = focus.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                focus.remove(&self.key);
            }
        }
    }
}

/// The card frames one cards subscription holds back: the newest version per card, in the order
/// each card was first held, until [HeldCards::deadline].
#[derive(Default)]
pub(super) struct HeldCards {
    order: Vec<CardKey>,
    /// Local cards are held as served ([WsHost::serve_card] at hold time); a later fence or read
    /// change arrives as a newer frame for the same card and replaces it.
    cards: HashMap<CardKey, ThreadCard>,
    pub(super) deadline: Option<tokio::time::Instant>,
}

/// Bytes of card JSON one `cards_changed` frame carries at most (well under the frame cap).
const BATCH_MAX_BYTES: usize = 512 * 1024;

impl HeldCards {
    pub(super) fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub(super) fn hold(&mut self, card: ThreadCard, window: Duration) {
        let key = key_of(&card);
        if self.cards.insert(key.clone(), card).is_none() {
            self.order.push(key);
        }
        self.deadline
            .get_or_insert_with(|| tokio::time::Instant::now() + window);
    }

    /// Drop the held version of this card (a newer frame for it goes out now).
    pub(super) fn forget(&mut self, key: &CardKey) {
        if self.cards.remove(key).is_some() {
            self.order.retain(|k| k != key);
        }
        if self.order.is_empty() {
            self.deadline = None;
        }
    }

    /// Drop everything held: an answer for the client's cursor covers it.
    pub(super) fn discard(&mut self) {
        self.order.clear();
        self.cards.clear();
        self.deadline = None;
    }

    /// Send what is held: one `card_changed`, or `cards_changed` frames for several. Returns how
    /// many cards went out.
    pub(super) fn flush(&mut self, tx: &Tx, sub_id: &str) -> usize {
        self.deadline = None;
        let order = std::mem::take(&mut self.order);
        let mut cards: Vec<ThreadCard> = Vec::with_capacity(order.len());
        for key in order {
            if let Some(card) = self.cards.remove(&key) {
                cards.push(card);
            }
        }
        self.cards.clear();
        let n = cards.len();
        if n == 1 {
            let card = cards.pop().expect("one card");
            send(
                tx,
                HostFrame::CardChanged {
                    sub_id: sub_id.to_owned(),
                    card: Box::new(card),
                },
            );
            return 1;
        }
        let head = match serde_json::to_string(sub_id) {
            Ok(id) => format!("{{\"type\":\"cards_changed\",\"subId\":{id},\"cards\":["),
            Err(_) => return 0,
        };
        let mut frame = String::new();
        let mut count = 0;
        for card in cards {
            let Ok(json) = serde_json::to_string(&card) else {
                tracing::error!("a held card failed to serialize and was not sent");
                continue;
            };
            if count > 0
                && (count == CARDS_CHANGED_MAX || frame.len() + json.len() > BATCH_MAX_BYTES)
            {
                frame.push_str("]}");
                send_text(tx, std::mem::take(&mut frame));
                count = 0;
            }
            if count == 0 {
                frame.push_str(&head);
            } else {
                frame.push(',');
            }
            frame.push_str(&json);
            count += 1;
        }
        if count > 0 {
            frame.push_str("]}");
            send_text(tx, frame);
        }
        n
    }
}
