//! A connection's outgoing queue: queued frames, the byte-counted sender and bounded Git progress.

use super::*;

/// A connection's outgoing queue, counted in bytes. The connection's own sender (command
/// results, errors, pings) never drops a frame; a subscription's sender ([Tx::for_subscription])
/// drops its frames once the queue is over the cap and remembers it, so the subscription can
/// resume from its client's cursor when the client has caught up.
/// Not a frame: put on a connection's queue after the first cards frames, it tells the socket
/// writer to call [WsHost::cards_caught_up] once every frame before it was written (a failed
/// write ends the connection first, so it never fires for frames that did not go out). Frames
/// are JSON objects, so this text never collides with one.
pub(super) const AFTER_CARDS_SENT: &str = "\u{0}goat2:after-cards-caught-up";

/// The subscription that sent a frame has been replaced or unsubscribed.
pub(crate) fn retired(live: &Option<Arc<AtomicBool>>) -> bool {
    live.as_ref()
        .is_some_and(|live| !live.load(Ordering::SeqCst))
}

#[derive(Debug)]
pub(crate) struct Outgoing {
    pub(super) body: Body,
    /// The queuing subscription is still the one its subId names ([Sub]): cleared when it is
    /// replaced or unsubscribed, after which the socket writer skips this frame, so nothing an
    /// ended subscription had queued goes out under a reused subId. None: not a subscription's.
    pub(super) live: Option<Arc<AtomicBool>>,
}
/// A frame's text. An `inbox` frame keeps the `items` JSON it shares with every other
/// subscription of the same snapshot ([InboxWire]) and becomes one text only when the socket
/// writer sends it, so a queued snapshot costs each subscription its own ids and part fields,
/// never another copy of the list.
#[derive(Debug)]
pub(super) enum Body {
    Text(String),
    Inbox {
        /// The frame up to and including `"items":`.
        head: String,
        items: Arc<str>,
        /// The rest of the frame after the `items` array.
        tail: String,
    },
    /// A frame every subscription of one broadcast value sends alike ([SharedFrame], Perf-R8):
    /// the text serialized once with an empty `subId`, shared by every subscription's queue, and
    /// this subscription's id, put in at `at` when the socket writer sends it.
    Shared {
        text: Arc<String>,
        /// Byte offset in `text` of the closing quote of the empty `subId`.
        at: usize,
        /// The subscription's id, escaped as the inside of a JSON string.
        sub: String,
    },
    /// A desktop relay request (P3-S): written only if its gate admits it right before the
    /// write (still pending on this attachment, deadline not passed, tab not known stale), which
    /// stamps its budgetMs; the write itself is bounded by the request's deadline. Otherwise
    /// dropped unsent.
    Relay {
        frame: Box<HostFrame>,
        /// Its serialized size when queued (queue accounting).
        len: usize,
        gate: crate::screen::relay::WriteGate,
    },
    /// Bounded 1-slot latest-only live desktop preview frame (N8): newer frames overwrite
    /// older unwritten JPEGs in place, and any JPEG whose control-state generation changed
    /// (Pause, Private, Stop, Revoke, mode narrowing) is dropped unsent right before socket write.
    PreviewFrame {
        slot: Arc<PreviewFrameSlot>,
    },
}

impl Outgoing {
    pub(super) fn text(text: String) -> Self {
        Self {
            body: Body::Text(text),
            live: None,
        }
    }
    /// Bytes of the frame as it goes on the socket.
    pub(super) fn len(&self) -> usize {
        match &self.body {
            Body::Text(text) => text.len(),
            Body::Inbox { head, items, tail } => head.len() + items.len() + tail.len(),
            Body::Shared { text, sub, .. } => text.len() + sub.len(),
            Body::Relay { len, .. } => *len,
            Body::PreviewFrame { .. } => 0,
        }
    }
    pub(super) fn is(&self, marker: &str) -> bool {
        matches!(&self.body, Body::Text(text) if text == marker)
    }
    /// Queued by a subscription that has since been replaced or unsubscribed: not to be sent.
    pub(super) fn retired(&self) -> bool {
        retired(&self.live)
    }
    /// The frame's text, joined here for an `inbox` frame.
    pub(super) fn into_text(self) -> String {
        match self.body {
            Body::Text(text) => text,
            Body::Relay { frame, .. } => serde_json::to_string(&frame).unwrap_or_default(),
            Body::PreviewFrame { slot } => slot
                .take_admitted()
                .map(|(text, _, _)| text)
                .unwrap_or_default(),
            Body::Inbox { head, items, tail } => {
                let mut text = String::with_capacity(head.len() + items.len() + tail.len());
                text.push_str(&head);
                text.push_str(&items);
                text.push_str(&tail);
                text
            }
            Body::Shared { text, at, sub } => {
                let (head, tail) = text.split_at(at);
                let mut joined = String::with_capacity(text.len() + sub.len());
                joined.push_str(head);
                joined.push_str(&sub);
                joined.push_str(tail);
                joined
            }
        }
    }
}
#[derive(Clone)]
pub(super) struct Tx {
    pub(super) inner: mpsc::UnboundedSender<Outgoing>,
    /// Bytes on the queue. They come off through [Tx::release] or [Tx::unreserve] only, which wake
    /// the subscriptions waiting for room.
    pub(super) queued: Arc<AtomicUsize>,
    /// Wakes [Tx::wait_drained] once the queue has room for a burst again.
    drained: Arc<tokio::sync::Notify>,
    /// Bytes ever queued and ever written to the socket on this connection.
    pub(super) enqueued: Arc<AtomicU64>,
    pub(super) sent: Arc<AtomicU64>,
    pub(super) cap: usize,
    pub(super) dropped: Option<Arc<AtomicBool>>,
    /// `enqueued` at the end of the connection's last whole burst (a reset's replay and
    /// snapshot, a full card list, a large flush). Until the client has read that far, bursts do
    /// not count against the cap: live frames get a whole cap of room on top of them. Shared by
    /// every subscription of the connection, so one subscription's unread replay never counts
    /// against another's live frames (review round 4 P2: two subscriptions reset each other).
    pub(super) burst_end: Arc<AtomicU64>,
    /// This subscription is still current ([Sub]); every frame queued through this sender
    /// carries it ([Outgoing::live]). None on the connection's own sender.
    pub(super) live: Option<Arc<AtomicBool>>,
}
impl Tx {
    pub(super) fn new(inner: mpsc::UnboundedSender<Outgoing>, cap: usize) -> Self {
        Self {
            inner,
            queued: Arc::new(AtomicUsize::new(0)),
            drained: Arc::default(),
            enqueued: Arc::new(AtomicU64::new(0)),
            sent: Arc::new(AtomicU64::new(0)),
            cap,
            dropped: None,
            burst_end: Arc::new(AtomicU64::new(0)),
            live: None,
        }
    }
    pub(super) fn for_subscription(&self) -> Self {
        Self {
            dropped: Some(Arc::new(AtomicBool::new(false))),
            ..self.tagged()
        }
    }
    /// The same queue for a new subscription whose frames are never dropped over the cap: every
    /// frame carries the subscription's own [Tx::live].
    pub(super) fn tagged(&self) -> Self {
        Self {
            live: Some(Arc::new(AtomicBool::new(true))),
            ..self.clone()
        }
    }
    /// The same queue without the drop: a replay and snapshot, a cards answer and a
    /// providers list always go out whole (a replay larger than the cap would otherwise drop its
    /// own frames and recover forever). Memory: every recovery first waits until the whole queue is
    /// under half the cap ([Tx::wait_drained]) and a large flush goes out whole only then, so the
    /// queue holds at most half the cap, the bursts in flight (one per recovering subscription)
    /// and a cap of live frames; after a burst call [Tx::burst_done].
    pub(super) fn unbounded(&self) -> Self {
        Self {
            dropped: None,
            ..self.clone()
        }
    }
    /// The whole burst just queued is not counted against the cap until the client has read
    /// past it.
    pub(super) fn burst_done(&self) {
        self.burst_end
            .fetch_max(self.enqueued.load(Ordering::SeqCst), Ordering::SeqCst);
    }
    /// Queued bytes up to the end of the connection's last burst that the client has not read.
    pub(super) fn unread_burst(&self) -> usize {
        let unread = self
            .burst_end
            .load(Ordering::SeqCst)
            .saturating_sub(self.sent.load(Ordering::SeqCst));
        usize::try_from(unread).unwrap_or(usize::MAX)
    }
    /// The queue has room for a whole burst: under half the cap, as a recovery waits for.
    pub(super) fn has_burst_room(&self) -> bool {
        self.queued.load(Ordering::SeqCst) <= self.cap / 2
    }
    /// Treat this subscription as behind: it answers its client's cursor again once the client
    /// has caught up.
    pub(super) fn mark_behind(&self) {
        if let Some(dropped) = &self.dropped {
            dropped.store(true, Ordering::SeqCst);
        }
    }
    /// A frame of this subscription was dropped over the cap (or the overflow trigger marked it). Every later frame
    /// on this sender is dropped too until the recovery ([Tx::wait_drained], then an answer over the unbounded
    /// sender), so a caller must not record anything as delivered (a cursor above all) for a frame sent while this
    /// is true: check it after the send.
    pub(super) fn behind(&self) -> bool {
        self.dropped
            .as_ref()
            .is_some_and(|d| d.load(Ordering::SeqCst))
    }
    /// Takes `len` bytes off the queue: a frame was written, or dropped for good.
    pub(super) fn release(&self, len: usize) {
        // The queue first: a frame measured in between must not find its burst read and still queued.
        self.queued.fetch_sub(len, Ordering::SeqCst);
        self.sent.fetch_add(len as u64, Ordering::SeqCst);
        self.wake_drained();
    }
    /// Takes `len` bytes off the queue's count that were never queued ([Tx::release] for those that were).
    pub(super) fn unreserve(&self, len: usize) {
        self.queued.fetch_sub(len, Ordering::SeqCst);
        self.wake_drained();
    }
    fn wake_drained(&self) {
        if self.has_burst_room() {
            self.drained.notify_waiters();
        }
    }
    /// Waits until the client has read the queue down to half the cap, then sends again. Nothing runs
    /// meanwhile: a client that stops reading can keep every subscription of its connection here.
    pub(super) async fn wait_drained(&self) {
        loop {
            // Before the look at the queue, so room made right after it still wakes this.
            let drained = self.drained.notified();
            if self.has_burst_room() || self.inner.is_closed() {
                break;
            }
            tokio::select! {
                () = drained => {}
                () = self.inner.closed() => break,
            }
        }
        if let Some(dropped) = &self.dropped {
            dropped.store(false, Ordering::SeqCst);
        }
    }
}
/// Changes tab reads (vcs_diff / vcs_patch) one connection may have in flight (v1 review.ts:48 reads 4
/// patches at once); more are refused with busy.
pub(super) const VCS_READS_IN_FLIGHT: usize = 4;

/// Maximum lifecycle `git_action_progress` frames emitted per `git_run_action`.
pub(crate) const MAX_GIT_ACTION_LIFECYCLE_EVENTS: usize = 256;
/// Maximum `hook_output` frames emitted per `git_run_action`.
pub(crate) const MAX_GIT_ACTION_OUTPUT_FRAMES: usize = 4_096;

/// Sends a serialized `git_action_progress` frame only when the connection queue stays under cap:
/// high-rate `hook_output` lines yield at half `tx.cap` (leaving headroom for lifecycle frames and
/// `command_result`), while lifecycle frames yield at `tx.cap`. Uses an atomic `fetch_update`
/// reservation on `tx.queued` so concurrent actions can never race past the connection byte cap.
pub(in crate::ws) fn try_send_bounded_git_progress_text(
    tx: &Tx,
    text: String,
    is_hook_output: bool,
) -> bool {
    let len = text.len();
    if tx.inner.is_closed() || len > limits::HOST_FRAME_MAX_BYTES {
        return false;
    }
    let limit = if is_hook_output { tx.cap / 2 } else { tx.cap };
    let reserved = tx
        .queued
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
            cur.checked_add(len).filter(|&next| next <= limit)
        })
        .is_ok();
    if !reserved {
        return false;
    }
    let mut out = Outgoing::text(text);
    out.live = tx.live.clone();
    if out.retired() {
        tx.unreserve(len);
        return false;
    }
    tx.enqueued.fetch_add(len as u64, Ordering::SeqCst);
    if tx.inner.send(out).is_err() {
        tx.release(len);
        return false;
    }
    true
}

/// Builds a bounded [`crate::forge::git_actions::progress::GitActionProgressSink`] for one
/// `git_run_action` call on either the local UI WS or a peer `/mesh/panel_stream` connection.
pub(in crate::ws) fn make_bounded_git_progress_sink(
    tx: Tx,
    req_id: String,
    cwd: String,
    action: goat2_contracts::GitStackedAction,
    machine: Option<goat2_contracts::MachineRef>,
) -> crate::forge::git_actions::progress::GitActionProgressSink {
    let lifecycle_count = Arc::new(AtomicUsize::new(0));
    let output_count = Arc::new(AtomicUsize::new(0));
    Arc::new(move |event| {
        if tx.inner.is_closed() {
            return;
        }
        let is_hook_output = matches!(
            event,
            goat2_contracts::GitActionProgressEvent::HookOutput { .. }
        );
        let counter = if is_hook_output {
            &output_count
        } else {
            &lifecycle_count
        };
        let max_count = if is_hook_output {
            MAX_GIT_ACTION_OUTPUT_FRAMES
        } else {
            MAX_GIT_ACTION_LIFECYCLE_EVENTS
        };
        if counter
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                (cur < max_count).then_some(cur + 1)
            })
            .is_err()
        {
            return;
        }
        let frame = HostFrame::GitActionProgress {
            machine: machine.clone(),
            req_id: req_id.clone(),
            cwd: cwd.clone(),
            action,
            event,
        };
        let Ok(text) = serde_json::to_string(&frame) else {
            counter.fetch_sub(1, Ordering::SeqCst);
            return;
        };
        if !try_send_bounded_git_progress_text(&tx, text, is_hook_output) {
            counter.fetch_sub(1, Ordering::SeqCst);
        }
    })
}
