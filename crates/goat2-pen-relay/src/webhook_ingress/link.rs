//! One uplink's webhook link: the deliveries waiting for their Hub's answer, and the one frame that may be on its way.
//! It lives on the uplink's socket from the node's Ready until the socket ends or the host detaches.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use goat2_pen_proto::webhook::{AckReason, EdgeAck, MAX_PENDING_REQUESTS};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

/// What a Hub answered for one delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HubReply {
    pub ack: EdgeAck,
    pub reason: Option<AckReason>,
}

impl From<EdgeAck> for HubReply {
    fn from(ack: EdgeAck) -> Self {
        HubReply { ack, reason: None }
    }
}

struct Waiting {
    last_id: u32,
    by_id: HashMap<u32, oneshot::Sender<HubReply>>,
    closed: bool,
}

pub(crate) struct Link {
    waiting: Mutex<Waiting>,
    /// One permit: the next delivery is written only once the node acknowledged the bytes of the last one.
    window: Arc<Semaphore>,
    requests: AtomicUsize,
    /// The host understands kept deliveries.
    takes_kept: AtomicBool,
}

impl Link {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Link {
            waiting: Mutex::new(Waiting {
                last_id: 0,
                by_id: HashMap::new(),
                closed: false,
            }),
            window: Arc::new(Semaphore::new(1)),
            requests: AtomicUsize::new(0),
            takes_kept: AtomicBool::new(false),
        })
    }

    pub(crate) fn set_takes_kept(&self, takes: bool) {
        self.takes_kept.store(takes, Ordering::SeqCst);
    }

    pub(crate) fn takes_kept(&self) -> bool {
        self.takes_kept.load(Ordering::SeqCst)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Ends the link: every waiting delivery learns that its Hub went away.
    pub(crate) fn close(&self) {
        let mut waiting = self.lock();
        waiting.closed = true;
        waiting.by_id.clear();
        drop(waiting);
        self.window.close();
    }

    /// The turn to write a frame; None once the link is closed.
    pub(crate) async fn turn(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.window).acquire_owned().await.ok()
    }

    /// A new delivery's id and where its answer arrives. Dropping the ticket forgets the delivery.
    pub(crate) fn expect(self: &Arc<Self>) -> Option<(Ticket, oneshot::Receiver<HubReply>)> {
        let mut waiting = self.lock();
        if waiting.closed {
            return None;
        }
        loop {
            waiting.last_id = waiting.last_id.wrapping_add(1);
            if waiting.last_id != 0 && !waiting.by_id.contains_key(&waiting.last_id) {
                break;
            }
        }
        let id = waiting.last_id;
        let (tx, rx) = oneshot::channel();
        waiting.by_id.insert(id, tx);
        drop(waiting);
        Some((
            Ticket {
                link: Arc::clone(self),
                id,
            },
            rx,
        ))
    }

    /// Hands an answer to its delivery. One that nobody waits for any more (its deadline passed) is dropped.
    pub(crate) fn answer(&self, id: u32, reply: HubReply) {
        if let Some(tx) = self.lock().by_id.remove(&id) {
            let _ = tx.send(reply);
        }
    }

    /// Counts a request of the Hub; None past the limit.
    pub(crate) fn begin_request(self: &Arc<Self>) -> Option<RequestSlot> {
        let slot = RequestSlot(Arc::clone(self));
        (self.requests.fetch_add(1, Ordering::SeqCst) < MAX_PENDING_REQUESTS).then_some(slot)
    }
}

pub(crate) struct Ticket {
    link: Arc<Link>,
    pub(crate) id: u32,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.link.lock().by_id.remove(&self.id);
    }
}

pub(crate) struct RequestSlot(Arc<Link>);

impl Drop for RequestSlot {
    fn drop(&mut self) {
        self.0.requests.fetch_sub(1, Ordering::SeqCst);
    }
}
