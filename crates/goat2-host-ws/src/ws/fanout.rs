//! Frames that every subscription of one broadcast value sends alike (a thread's finished line or
//! started item, a changed card), serialized once for all of them (Perf-R8).
//!
//! Each subscription of a thread or of the cards used to clone the broadcast value and serialize its
//! own frame, which differs from every other subscription's only in `subId`: N connected clients
//! (desktop, web, phone, peers) cost N clones and N serializations of the same line. Now the first
//! subscription to send a value serializes its frame once with an empty `subId` ([SharedFrame]),
//! kept by [FanoutWires] under the value's `Arc`; every subscription queues that text with its own
//! id ([Body::Shared]) and the socket writer puts the id in as it writes the frame. The bytes on the
//! wire are exactly what serializing the frame for that subscription gives.

use super::*;
use std::sync::{LazyLock, Mutex, OnceLock, Weak};

/// The wire key a shared frame leaves empty: `subId` with an empty string.
const EMPTY_SUB_ID: &str = "\"subId\":\"\"";
/// `subId` comes right after `type` in every frame shared here (`machine` is absent for this
/// host): a key found further in is somebody else's, and the frame is not shared.
const SUB_ID_WITHIN: usize = 64;

/// One frame serialized with an empty `subId`, and where the id goes. Cheap to clone.
#[derive(Debug, Clone)]
pub(super) struct SharedFrame {
    text: Arc<String>,
    /// Byte offset of the closing quote of the empty `subId`.
    at: usize,
}

impl SharedFrame {
    /// `frame` serialized, cut inside its empty `subId`. None: it failed to serialize or has no
    /// empty `subId` right after its type; the caller then sends its own frame.
    pub(super) fn new(frame: &impl serde::Serialize) -> Option<Self> {
        let text = serde_json::to_string(frame).ok()?;
        let at = text.find(EMPTY_SUB_ID).filter(|at| *at < SUB_ID_WITHIN)? + EMPTY_SUB_ID.len() - 1;
        Some(Self {
            text: Arc::new(text),
            at,
        })
    }

    /// Bytes of the shared text (without any id).
    pub(super) fn len(&self) -> usize {
        self.text.len()
    }

    /// The frame for one subscription, as queued: the shared text and `sub_id` as a JSON string body.
    pub(super) fn outgoing(&self, sub_id: &str) -> Outgoing {
        Outgoing {
            body: Body::Shared {
                text: Arc::clone(&self.text),
                at: self.at,
                sub: json_string_body(sub_id),
            },
            live: None,
        }
    }
}

/// `value` as the inside of a JSON string (between its quotes), escaped as serde_json escapes it.
pub(super) fn json_string_body(value: &str) -> String {
    // serde_json escapes only the quote, the backslash and control characters.
    if !value.bytes().any(|b| b == b'"' || b == b'\\' || b < 0x20) {
        return value.to_owned();
    }
    let quoted = serde_json::to_string(value).unwrap_or_default();
    quoted
        .strip_prefix('"')
        .and_then(|q| q.strip_suffix('"'))
        .unwrap_or_default()
        .to_owned()
}

/// What a kept frame was built from. Held weakly: the source's allocation stays while the entry
/// lives, so its address (the key) is never another live value's.
enum Source {
    Line(Weak<LogLine>),
    Item(Weak<TurnItem>),
    Card(Weak<goat2_contracts::ThreadCard>),
}

impl Source {
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Line(a), Self::Line(b)) => a.ptr_eq(b),
            (Self::Item(a), Self::Item(b)) => a.ptr_eq(b),
            (Self::Card(a), Self::Card(b)) => a.ptr_eq(b),
            _ => false,
        }
    }
}

/// A built frame and, for a card, the served card it carries: a subscription whose served card
/// differs (its host-derived state changed in between) sends its own frame.
struct Built {
    frame: SharedFrame,
    card: Option<goat2_contracts::ThreadCard>,
    /// What keeping it costs: the text, and a kept card counted at its serialized size (about
    /// the frame's).
    bytes: usize,
}

type Cell = OnceLock<Option<Built>>;

struct Entry {
    source: Source,
    /// The thread of a line or item frame (its `threadId`).
    thread: Option<ThreadId>,
    cell: Arc<Cell>,
    /// Bytes of the built text, once counted.
    bytes: usize,
}

#[derive(Default)]
struct Ring {
    /// Oldest first.
    entries: std::collections::VecDeque<Entry>,
    bytes: usize,
}

/// Most frames kept; frames still queued keep their own share of the text.
pub(super) const FANOUT_MAX_FRAMES: usize = 256;
/// Most bytes kept ([Built::bytes]).
pub(super) const FANOUT_MAX_BYTES: usize = 16 * 1024 * 1024;
/// A frame larger than this is never kept: it goes out as its refusal (C5-28) anyway, and each
/// subscription builds its own as before Perf-R8.
pub(super) const FANOUT_MAX_FRAME_BYTES: usize = limits::HOST_FRAME_MAX_BYTES;

/// The frames built for recent broadcast values, found by every subscription sending the same
/// value. Bounded by [FANOUT_MAX_FRAMES] and [FANOUT_MAX_BYTES], oldest out first; a value evicted
/// before every subscription sent it is serialized again by the next one (same bytes, only slower).
#[derive(Default)]
pub(super) struct FanoutWires {
    ring: Mutex<Ring>,
    /// Frames serialized so far (a test and benchmark probe).
    pub(super) built: AtomicU64,
}

/// The host process's fanout cache. Every router (UI, phone, peer) serves subscriptions of the
/// same host broadcasts, and a key is the value's own allocation, so one cache serves them all.
pub(super) static FANOUT: LazyLock<FanoutWires> = LazyLock::new(FanoutWires::default);

impl FanoutWires {
    /// The cell for `source`'s frame, new and empty when there is none. None: the entry for the
    /// same value names another thread (never in practice), so the caller sends its own frame.
    fn cell(&self, source: Source, thread: Option<&ThreadId>) -> Option<Arc<Cell>> {
        let mut ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = ring.entries.iter().rev().find(|e| e.source.is(&source)) {
            return (entry.thread.as_ref() == thread).then(|| Arc::clone(&entry.cell));
        }
        let cell: Arc<Cell> = Arc::default();
        ring.entries.push_back(Entry {
            source,
            thread: thread.cloned(),
            cell: Arc::clone(&cell),
            bytes: 0,
        });
        while ring.entries.len() > FANOUT_MAX_FRAMES {
            if let Some(old) = ring.entries.pop_front() {
                ring.bytes -= old.bytes;
            }
        }
        Some(cell)
    }

    /// Counts a frame just built against [FANOUT_MAX_BYTES], dropping the oldest frames over it;
    /// one over [FANOUT_MAX_FRAME_BYTES] is dropped at once.
    fn note_built(&self, cell: &Arc<Cell>, bytes: usize) {
        self.built.fetch_add(1, Ordering::Relaxed);
        let mut ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        let Some(at) = ring.entries.iter().position(|e| Arc::ptr_eq(&e.cell, cell)) else {
            return;
        };
        if bytes > FANOUT_MAX_FRAME_BYTES {
            ring.entries.remove(at);
            return;
        }
        ring.entries[at].bytes = bytes;
        ring.bytes += bytes;
        while ring.bytes > FANOUT_MAX_BYTES && ring.entries.len() > 1 {
            if let Some(old) = ring.entries.pop_front() {
                ring.bytes -= old.bytes;
            }
        }
    }

    /// Frames and bytes kept (tests).
    #[cfg(test)]
    pub(super) fn kept(&self) -> (usize, usize) {
        let ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        (ring.entries.len(), ring.bytes)
    }

    /// What `cell` holds, built by its first caller with `build` (the others wait for it).
    fn built<'c>(
        &self,
        cell: &'c Arc<Cell>,
        build: impl FnOnce() -> Option<Built>,
    ) -> Option<&'c Built> {
        let mut made = None;
        let built = cell.get_or_init(|| {
            let built = build();
            made = built.as_ref().map(|b| b.bytes);
            built
        });
        if let Some(bytes) = made {
            self.note_built(cell, bytes);
        }
        built.as_ref()
    }

    /// The `thread_event` frame of `line` on `thread`.
    pub(super) fn line(&self, thread: &ThreadId, line: &Arc<LogLine>) -> Option<SharedFrame> {
        let cell = self.cell(Source::Line(Arc::downgrade(line)), Some(thread))?;
        let built = self.built(&cell, || {
            let mut line_owned = (**line).clone();
            goat2_host_kit::genui_sanitize::sanitize_log_line(&mut line_owned);
            let frame = HostFrame::ThreadEvent {
                machine: None,
                sub_id: String::new(),
                thread_id: thread.clone(),
                line: Box::new(line_owned),
            };
            let frame = SharedFrame::new(&frame)?;
            Some(Built {
                bytes: frame.len(),
                frame,
                card: None,
            })
        })?;
        Some(built.frame.clone())
    }

    /// The `item_started` frame of `item` on `thread`.
    pub(super) fn item(&self, thread: &ThreadId, item: &Arc<TurnItem>) -> Option<SharedFrame> {
        let cell = self.cell(Source::Item(Arc::downgrade(item)), Some(thread))?;
        let built = self.built(&cell, || {
            let mut item_owned = (**item).clone();
            goat2_host_kit::genui_sanitize::sanitize_turn_item(&mut item_owned);
            let frame = SharedFrame::new(&started_frame("", thread, &item_owned))?;
            Some(Built {
                bytes: frame.len(),
                frame,
                card: None,
            })
        })?;
        Some(built.frame.clone())
    }

    /// The `card_changed` frame of `card`, served from the broadcast `source`: None when the
    /// card the shared frame carries is not this one.
    pub(super) fn card(
        &self,
        source: &Arc<goat2_contracts::ThreadCard>,
        card: &goat2_contracts::ThreadCard,
    ) -> Option<SharedFrame> {
        let cell = self.cell(Source::Card(Arc::downgrade(source)), None)?;
        let mut here = false;
        let built = self.built(&cell, || {
            here = true;
            let frame = HostFrame::CardChanged {
                sub_id: String::new(),
                card: Box::new(card.clone()),
            };
            let shared = SharedFrame::new(&frame)?;
            let HostFrame::CardChanged { card, .. } = frame else {
                return None;
            };
            Some(Built {
                bytes: 2 * shared.len(),
                frame: shared,
                card: Some(*card),
            })
        })?;
        (here || built.card.as_ref() == Some(card)).then(|| built.frame.clone())
    }
}

/// Queues `frame` for `sub_id` on `tx`, as [send] queues a frame it serialized.
pub(super) fn send_shared(tx: &Tx, sub_id: &str, frame: &SharedFrame) {
    let out = frame.outgoing(sub_id);
    if out.len() > limits::HOST_FRAME_MAX_BYTES {
        // Its refusal (C5-28), as for any frame over the cap.
        return send_text(tx, out.into_text());
    }
    enqueue(tx, out);
}

/// Queues `frame` for `sub_id`, as [send_whole_if_large] queues a frame it serialized.
pub(super) fn send_shared_whole_if_large(tx: &Tx, full: &Tx, sub_id: &str, frame: &SharedFrame) {
    let out = frame.outgoing(sub_id);
    let len = out.len();
    if len > limits::HOST_FRAME_MAX_BYTES {
        return send_text_whole_if_large(tx, full, out.into_text());
    }
    if len > FLUSH_PIECE_BYTES && !tx.behind() && tx.has_burst_room() {
        enqueue(full, out);
        tx.burst_done();
    } else {
        enqueue(tx, out);
    }
}

/// A live `thread_event` for `line`, serialized once for every subscription of `thread`.
pub(super) fn send_line(
    wires: &FanoutWires,
    tx: &Tx,
    full: &Tx,
    sub_id: &str,
    thread: &ThreadId,
    line: &Arc<LogLine>,
) {
    match wires.line(thread, line) {
        Some(frame) => send_shared_whole_if_large(tx, full, sub_id, &frame),
        None => {
            let mut line_owned = (**line).clone();
            goat2_host_kit::genui_sanitize::sanitize_log_line(&mut line_owned);
            send_whole_if_large(
                tx,
                full,
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id: sub_id.to_owned(),
                    thread_id: thread.clone(),
                    line: Box::new(line_owned),
                },
            );
        }
    }
}

/// A live `item_started` for `item`, serialized once for every subscription of `thread`.
pub(super) fn send_item(
    wires: &FanoutWires,
    tx: &Tx,
    full: &Tx,
    sub_id: &str,
    thread: &ThreadId,
    item: &Arc<TurnItem>,
) {
    match wires.item(thread, item) {
        Some(frame) => send_shared_whole_if_large(tx, full, sub_id, &frame),
        None => {
            let mut item_owned = (**item).clone();
            goat2_host_kit::genui_sanitize::sanitize_turn_item(&mut item_owned);
            send_whole_if_large(tx, full, started_frame(sub_id, thread, &item_owned));
        }
    }
}

/// A live `card_changed` for `card` (served from `source`), serialized once for every
/// subscription that serves the same card.
pub(super) fn send_card(
    wires: &FanoutWires,
    tx: &Tx,
    sub_id: &str,
    source: &Arc<goat2_contracts::ThreadCard>,
    card: goat2_contracts::ThreadCard,
) {
    match wires.card(source, &card) {
        Some(frame) => send_shared(tx, sub_id, &frame),
        None => send(
            tx,
            HostFrame::CardChanged {
                sub_id: sub_id.to_owned(),
                card: Box::new(card),
            },
        ),
    }
}
