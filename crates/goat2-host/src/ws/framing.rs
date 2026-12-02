//! Frame queuing, backpressure accounting, cap refusals, and connection-lifetime guards.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use crate::api::WsHost;
use goat2_contracts::{ClientFrame, HostFrame, ItemId, limits};
use serde::Deserialize;
use serde_json::Value;
use tokio::{sync::mpsc, task::JoinHandle};

pub(super) const FIRST_REMOTE_CAUGHT_UP_WAIT: Duration = Duration::from_secs(2);

pub(super) const FLUSH_PIECE_BYTES: usize = 16 * 1024;

/// `text` cut at char boundaries into pieces of at most `max` bytes (a char longer than
/// `max` stays whole).
#[derive(Clone, Copy)]
pub struct WsOptions {
    pub ping_interval: Duration,
    /// Bytes a connection may have queued for the client; past it, subscription frames are
    /// dropped and the subscription answers its client's cursor again once the client has caught
    /// up (PRD perf.md #14 invariant 6: a resume, a reset only when the store answers one).
    pub queue_cap_bytes: usize,
    /// Text deltas are coalesced per item for this long, or up to `coalesce_bytes`.
    pub coalesce: Duration,
    pub coalesce_bytes: usize,
    /// How long the first cards_caught_up of a cursorless includeRemote subscription may wait for remote machines
    /// ([FIRST_REMOTE_CAUGHT_UP_WAIT]; tests set their own so a loaded machine cannot race it).
    pub first_remote_wait: Duration,
}
impl Default for WsOptions {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_secs(limits::PING_INTERVAL_SECS),
            queue_cap_bytes: 8 * 1024 * 1024,
            coalesce: Duration::from_millis(25),
            coalesce_bytes: 4096,
            first_remote_wait: FIRST_REMOTE_CAUGHT_UP_WAIT,
        }
    }
}
/// Tests: holds the socket writer of every connection of one router (frames stay queued) until
/// resumed, and reads how many bytes its connections have queued, so a test can have a
/// subscription queue frames and replace it before any of them is written.
#[derive(Default)]
pub(crate) struct WriterPause {
    pub(super) held: tokio::sync::watch::Sender<bool>,
    pub(super) queued: std::sync::Mutex<Vec<Arc<AtomicU64>>>,
    /// Frames held on the terminal and workspace channels, as a held writer last counted them.
    side: AtomicUsize,
}
impl WriterPause {
    pub(super) fn held(&self) -> bool {
        *self.held.borrow()
    }
    /// Resumed, or a moment passed (a held writer counts its side channels each time).
    pub(super) async fn resumed_or_tick(&self) {
        let mut held = self.held.subscribe();
        tokio::select! {
            _ = held.wait_for(|held| !held) => {}
            () = tokio::time::sleep(Duration::from_millis(2)) => {}
        }
    }
    pub(super) fn note_side(&self, frames: usize) {
        self.side.store(frames, Ordering::SeqCst);
    }
    /// Frames held on one connection's terminal and workspace channels.
    #[cfg(test)]
    pub(super) fn side(&self) -> usize {
        self.side.load(Ordering::SeqCst)
    }
    #[cfg(test)]
    pub(super) fn hold(&self, held: bool) {
        self.held.send_replace(held);
    }
    /// Bytes ever queued on this router's connections.
    #[cfg(test)]
    pub(super) fn queued(&self) -> u64 {
        let queued = self.queued.lock().unwrap_or_else(|p| p.into_inner());
        queued.iter().map(|q| q.load(Ordering::SeqCst)).sum()
    }
}

/// One subscription of a connection. Dropping it (a subscribe with the same subId replaces it,
/// an unsubscribe, the connection's end) retires its frames ([Outgoing::live]) and then aborts
/// its task: a frame it had queued and one its task queues before it stops are never written,
/// so the next subscription under that subId starts clean.
pub(super) struct Sub {
    handle: JoinHandle<()>,
    pub(super) resync: Option<mpsc::UnboundedSender<ItemId>>,
    pub(super) live: Option<Arc<AtomicBool>>,
}
impl Sub {
    pub(super) fn new(
        handle: JoinHandle<()>,
        resync: Option<mpsc::UnboundedSender<ItemId>>,
        live: Option<Arc<AtomicBool>>,
    ) -> Self {
        Self {
            handle,
            resync,
            live,
        }
    }
}
impl Drop for Sub {
    fn drop(&mut self) {
        if let Some(live) = &self.live {
            live.store(false, Ordering::SeqCst);
        }
        self.handle.abort();
    }
}
/// A connection's outgoing queue, counted in bytes. The connection's own sender (command
/// results, errors, pings) never drops a frame; a subscription's sender ([Tx::for_subscription])
/// drops its frames once the queue is over the cap and remembers it, so the subscription can
/// resume from its client's cursor when the client has caught up.
/// Not a frame: put on a connection's queue after the first cards frames, it tells the socket
/// writer to call [WsHost::cards_caught_up] once every frame before it was written (a failed
/// write ends the connection first, so it never fires for frames that did not go out). Frames
/// are JSON objects, so this text never collides with one.
pub(super) const AFTER_CARDS_SENT: &str = "\u{0}goat2:after-cards-caught-up";

/// One frame on a connection's outgoing queue, with the subscription that queued it.
/// A frame on a connection's terminal or workspace channel, with the subscription that sent it
/// ([Sub]; None for an answer to a request): the writer skips it once that subscription ended.
pub(crate) type Tagged = (Value, Option<Arc<AtomicBool>>);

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
            Body::Relay { len, .. } => *len,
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
            Body::Inbox { head, items, tail } => {
                let mut text = String::with_capacity(head.len() + items.len() + tail.len());
                text.push_str(&head);
                text.push_str(&items);
                text.push_str(&tail);
                text
            }
        }
    }
}
#[derive(Clone)]
pub(super) struct Tx {
    pub(super) inner: mpsc::UnboundedSender<Outgoing>,
    pub(super) queued: Arc<AtomicUsize>,
    /// Bytes ever queued and ever written to the socket on this connection.
    pub(super) enqueued: Arc<AtomicU64>,
    pub(super) sent: Arc<AtomicU64>,
    cap: usize,
    pub(super) dropped: Option<Arc<AtomicBool>>,
    /// `enqueued` at the end of the connection's last whole burst (a reset's replay and
    /// snapshot, a full card list, a large flush). Until the client has read that far, bursts do
    /// not count against the cap: live frames get a whole cap of room on top of them. Shared by
    /// every subscription of the connection, so one subscription's unread replay never counts
    /// against another's live frames (review round 4 P2: two subscriptions reset each other).
    burst_end: Arc<AtomicU64>,
    /// This subscription is still current ([Sub]); every frame queued through this sender
    /// carries it ([Outgoing::live]). None on the connection's own sender.
    pub(super) live: Option<Arc<AtomicBool>>,
}
impl Tx {
    pub(super) fn new(inner: mpsc::UnboundedSender<Outgoing>, cap: usize) -> Self {
        Self {
            inner,
            queued: Arc::new(AtomicUsize::new(0)),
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
    /// Waits until the client has read the queue down to half the cap, then sends again.
    pub(super) async fn wait_drained(&self) {
        while self.queued.load(Ordering::SeqCst) > self.cap / 2 {
            if self.inner.is_closed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if let Some(dropped) = &self.dropped {
            dropped.store(false, Ordering::SeqCst);
        }
    }
}
/// Changes tab reads (vcs_diff / vcs_patch) one connection may have in flight (v1 review.ts:48 reads 4
/// patches at once); more are refused with busy.
pub(super) const VCS_READS_IN_FLIGHT: usize = 4;

pub(super) fn send(tx: &Tx, frame: impl serde::Serialize) {
    let Ok(text) = serde_json::to_string(&frame) else {
        // Never the frame content (it can hold sign-in links): only that it was dropped.
        tracing::error!("a frame failed to serialize and was not sent");
        return;
    };
    send_text(tx, text);
}

/// A live frame larger than one flush piece (a big log line) goes out whole, like a large
/// text flush, while the queue is under half the cap; otherwise through the capped sender. So a
/// client that keeps up is not reset by one large line (perf review r5 P3).
pub(super) fn send_whole_if_large(tx: &Tx, full: &Tx, frame: impl serde::Serialize) {
    let Ok(text) = serde_json::to_string(&frame) else {
        tracing::error!("a frame failed to serialize and was not sent");
        return;
    };
    if text.len() > FLUSH_PIECE_BYTES && !tx.behind() && tx.has_burst_room() {
        send_text(full, text);
        tx.burst_done();
    } else {
        send_text(tx, text);
    }
}

pub(super) fn send_text(tx: &Tx, text: String) {
    // C5-28: a frame over the cap becomes its refusal before the queue sees it, so the
    // subscription queue's overflow drop below never swallows it (and the queue never holds it).
    enqueue(tx, Outgoing::text(within_frame_cap(text)));
}

/// Puts a frame within [limits::HOST_FRAME_MAX_BYTES] on the queue, or drops it on a
/// subscription's sender over the cap ([Tx::for_subscription]).
pub(super) fn enqueue(tx: &Tx, mut out: Outgoing) {
    out.live = tx.live.clone();
    // A subscription already replaced or unsubscribed (its task not yet stopped) queues nothing.
    if out.retired() {
        return;
    }
    let len = out.len();
    if let Some(dropped) = &tx.dropped
        && (dropped.load(Ordering::SeqCst)
            || tx.queued.load(Ordering::SeqCst) + len > tx.cap.saturating_add(tx.unread_burst()))
    {
        dropped.store(true, Ordering::SeqCst);
        return;
    }
    tx.queued.fetch_add(len, Ordering::SeqCst);
    tx.enqueued.fetch_add(len as u64, Ordering::SeqCst);
    if tx.inner.send(out).is_err() {
        tx.queued.fetch_sub(len, Ordering::SeqCst);
        tx.sent.fetch_add(len as u64, Ordering::SeqCst);
    }
}

/// `code` of the `error` frame, and `reason` of the `command_result`, that replace a frame over
/// [limits::HOST_FRAME_MAX_BYTES] (C5-28).
pub(super) const PAYLOAD_TOO_LARGE: &str = "payload_too_large";
/// Fixed text of a refused subscription or connection frame (never its size or content).
pub(super) const FRAME_TOO_LARGE: &str =
    "this frame was larger than the host sends and was not sent";
/// Fixed text of a refused answer to a request.
pub(super) const ANSWER_TOO_LARGE: &str =
    "the answer was larger than the host sends and was not sent; narrow the request";

/// The ids of an outgoing frame, read from its text only when it is over the cap: every other
/// field is skipped without being kept.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct FrameIds {
    #[serde(rename = "type")]
    kind: Option<String>,
    sub_id: Option<String>,
    req_id: Option<String>,
}

/// C5-28 backstop on each frame's text where it enters a host socket's outgoing path, so every
/// producer is covered and nothing is serialized twice: [send_text], which every queued frame of
/// the UI connection and of the peer router ([peer]) goes through, before its queue's overflow
/// decision; and the UI connection's writer for the terminal and terminal/files channels, which
/// do not use that queue. A frame within [limits::HOST_FRAME_MAX_BYTES] goes on as it is; a
/// larger one is never cut and goes on as its refusal ([over_cap_refusal]). Inbox parts never
/// reach this over the cap: their producer applies the same refusal first and ends the
/// subscription (C5-28 rule 4, [inbox]).
pub(super) fn within_frame_cap(text: String) -> String {
    if text.len() <= limits::HOST_FRAME_MAX_BYTES {
        return text;
    }
    let bytes = text.len();
    // A host frame is always a JSON object with string ids; anything else is refused without ids.
    let ids: FrameIds = serde_json::from_str(&text).unwrap_or_default();
    drop(text);
    let refusal = over_cap_refusal(ids.kind.as_deref(), bytes, ids.sub_id, ids.req_id);
    serde_json::to_string(&refusal).expect("a refusal frame serializes")
}

/// The frame that replaces one of `bytes` over [limits::HOST_FRAME_MAX_BYTES] (C5-28), logged at
/// warn with the frame type, its size and its ids only:
/// - `command_result`: the same `reqId` answered `resource_exhausted` / `payload_too_large`;
/// - a subscription frame: `error` `payload_too_large` for its `subId`; the subscription stays
///   open and its next frames go out;
/// - another answer to a request (`page`, `vcs_diff`, ...): `error` `payload_too_large` with its
///   `reqId`, as those requests are refused today;
/// - a frame with neither id: `error` `payload_too_large` without ids; the connection stays open.
pub(super) fn over_cap_refusal(
    kind: Option<&str>,
    bytes: usize,
    sub_id: Option<String>,
    req_id: Option<String>,
) -> HostFrame {
    let frame_type = kind
        .filter(|t| {
            !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .unwrap_or("unknown");
    #[cfg(test)]
    OVER_CAP_WARNINGS.with(|n| n.set(n.get() + 1));
    tracing::warn!(
        frame_type = %frame_type,
        bytes,
        cap = limits::HOST_FRAME_MAX_BYTES,
        sub_id = ?sub_id.as_deref(),
        req_id = ?req_id.as_deref(),
        "a frame over the host frame cap was not sent (C5-28)"
    );
    match (frame_type, sub_id, req_id) {
        ("command_result", _, Some(req_id)) => HostFrame::command_err(
            req_id,
            goat2_contracts::CommandError {
                code: goat2_contracts::AgentSurfaceErrorCode::ResourceExhausted,
                reason: PAYLOAD_TOO_LARGE.into(),
                message: ANSWER_TOO_LARGE.into(),
                retryable: false,
                details: None,
            },
        ),
        (_, Some(sub_id), _) => HostFrame::Error {
            sub_id: Some(sub_id),
            req_id: None,
            code: PAYLOAD_TOO_LARGE.into(),
            message: FRAME_TOO_LARGE.into(),
        },
        (_, None, Some(req_id)) => HostFrame::Error {
            sub_id: None,
            req_id: Some(req_id),
            code: PAYLOAD_TOO_LARGE.into(),
            message: ANSWER_TOO_LARGE.into(),
        },
        (_, None, None) => HostFrame::Error {
            sub_id: None,
            req_id: None,
            code: PAYLOAD_TOO_LARGE.into(),
            message: FRAME_TOO_LARGE.into(),
        },
    }
}
pub(super) fn error(
    tx: &Tx,
    sub_id: Option<String>,
    req_id: Option<String>,
    code: &str,
    message: impl ToString,
) {
    send(
        tx,
        HostFrame::Error {
            sub_id,
            req_id,
            code: code.into(),
            message: message.to_string(),
        },
    );
}
/// The bad_frame message for a frame that failed to parse or decode. serde's own text can quote
/// the offending input (`invalid type: string "..."`), and a frame can carry secrets (credentials in
/// provider_auth_respond, message text), so the reply names only the position or the frame type.
// Only classify a path length error as a command refusal if the rest of the frame decodes. This
// preserves the normal bad_frame path for malformed requests and never includes the input in reply.
pub(super) fn overlong_worktree_path(value: &Value) -> Option<String> {
    let key = match value.get("type")?.as_str()? {
        "list_worktrees" => "repo",
        "remove_worktree" => "path",
        _ => return None,
    };
    let raw = value.get(key)?.as_str()?;
    let path = goat2_contracts::ProjectText::parse(raw).ok()?;
    if path.as_str().encode_utf16().count() <= 4096 {
        return None;
    }
    let mut checked = value.clone();
    checked[key] = Value::String("/worktree".into());
    let frame: ClientFrame = serde_json::from_value(checked).ok()?;
    if !matches!(
        frame,
        ClientFrame::ListWorktrees { .. } | ClientFrame::RemoveWorktree { .. }
    ) {
        return None;
    }
    value.get("reqId")?.as_str().map(str::to_owned)
}

pub(super) fn bad_frame_message(
    value: Option<&Value>,
    parse: Option<&serde_json::Error>,
) -> String {
    if let Some(e) = parse {
        return format!(
            "the frame is not valid JSON (line {}, column {})",
            e.line(),
            e.column()
        );
    }
    let tag = value
        .and_then(|v| v.get("type"))
        .and_then(Value::as_str)
        .filter(|t| {
            !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        });
    match tag {
        Some(tag) => format!("not a valid {tag} frame"),
        None => "not a valid client frame".into(),
    }
}
pub(super) static NEXT_UI_CONN_ID: AtomicU64 = AtomicU64::new(1);

pub(super) struct UiConnGuard {
    pub(super) host: Arc<dyn WsHost>,
    pub(super) conn_id: u64,
    pub(super) alive: Arc<AtomicBool>,
}

impl Drop for UiConnGuard {
    fn drop(&mut self) {
        // Mark dead BEFORE calling disconnect_ui so any detached command task racing into
        // InterestState either sees alive==false or runs before disconnect_ui removes conn_id.
        self.alive.store(false, Ordering::SeqCst);
        self.host.disconnect_ui(self.conn_id);
    }
}

#[cfg(test)]
thread_local! {
    /// Over-cap warnings [over_cap_refusal] logged on this thread: the check of "it was
    /// logged" that does not depend on tracing's callsite interest cache.
    pub(super) static OVER_CAP_WARNINGS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
