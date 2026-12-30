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
    text: Arc<str>,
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
            text: Arc::from(text),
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

/// Borrowed `HostFrame::CardChanged` serializer (exact field order: `type`, `subId`, `card`) so
/// building a shared frame never clones `ThreadCard`.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CardChangedFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    card: &'a goat2_contracts::ThreadCard,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BotChangedFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    bot: &'a goat2_contracts::BotProfile,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BotWorkChangedFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    bot_id: &'a BotId,
    rows: &'a [goat2_contracts::BotWorkRow],
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ProactiveChangedFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    sub_id: &'a str,
    status: &'a goat2_contracts::ProactiveStatusSnapshot,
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
    Bot(Weak<goat2_contracts::BotProfile>),
    BotWork(Weak<Vec<goat2_contracts::BotWorkRow>>),
    Proactive(Weak<goat2_contracts::ProactiveStatusSnapshot>),
}

impl Source {
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Line(a), Self::Line(b)) => a.ptr_eq(b),
            (Self::Item(a), Self::Item(b)) => a.ptr_eq(b),
            (Self::Card(a), Self::Card(b)) => a.ptr_eq(b),
            (Self::Bot(a), Self::Bot(b)) => a.ptr_eq(b),
            (Self::BotWork(a), Self::BotWork(b)) => a.ptr_eq(b),
            (Self::Proactive(a), Self::Proactive(b)) => a.ptr_eq(b),
            _ => false,
        }
    }

    fn is_alive(&self) -> bool {
        match self {
            Self::Line(w) => w.strong_count() > 0,
            Self::Item(w) => w.strong_count() > 0,
            Self::Card(w) => w.strong_count() > 0,
            Self::Bot(w) => w.strong_count() > 0,
            Self::BotWork(w) => w.strong_count() > 0,
            Self::Proactive(w) => w.strong_count() > 0,
        }
    }
}

/// How a cached `card_changed` frame compares against another subscription's served card.
/// Avoiding a full `ThreadCard` clone when the served card equals its broadcast `source`
/// (100% of remote cards and unmodified local cards) cuts heap retention in half.
enum CachedCard {
    MatchesSource,
    Custom(Box<goat2_contracts::ThreadCard>),
}

/// A built frame and, for a card, how to verify another subscription serves the same card: a
/// subscription whose served card differs (its host-derived state changed in between) sends its
/// own frame.
struct Built {
    frame: SharedFrame,
    card: Option<CachedCard>,
    /// What keeping it costs: the text, plus a custom served card when retained.
    bytes: usize,
}

type Cell = OnceLock<Option<Built>>;

struct Entry {
    source: Source,
    /// The thread of a line or item frame (its `threadId`), or the `botId` of a `bot_work_changed`
    /// frame (so even a shared `Arc<Vec<BotWorkRow>>` across two bots cannot collide).
    scope: Option<String>,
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
    /// Drops entries whose broadcast source `Arc` has been freed so orphaned JSON never stays
    /// pinned in the global ring while the host is idle.
    fn prune_dead(ring: &mut Ring) {
        ring.entries.retain(|entry| {
            if entry.source.is_alive() {
                true
            } else {
                ring.bytes = ring.bytes.saturating_sub(entry.bytes);
                false
            }
        });
    }

    /// The cell for `source`'s frame, new and empty when there is none. None: the entry for the
    /// same value names another scope (thread or bot), so the caller sends its own frame.
    fn cell(&self, source: Source, scope: Option<&str>) -> Option<Arc<Cell>> {
        let mut ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        Self::prune_dead(&mut ring);
        if let Some(entry) = ring.entries.iter().rev().find(|e| e.source.is(&source)) {
            return (entry.scope.as_deref() == scope).then(|| Arc::clone(&entry.cell));
        }
        let cell: Arc<Cell> = Arc::default();
        ring.entries.push_back(Entry {
            source,
            scope: scope.map(str::to_owned),
            cell: Arc::clone(&cell),
            bytes: 0,
        });
        while ring.entries.len() > FANOUT_MAX_FRAMES {
            if let Some(old) = ring.entries.pop_front() {
                ring.bytes = ring.bytes.saturating_sub(old.bytes);
            }
        }
        Some(cell)
    }

    /// Counts a frame just built against [FANOUT_MAX_BYTES], dropping the oldest frames over it;
    /// one over [FANOUT_MAX_FRAME_BYTES] is dropped at once.
    fn note_built(&self, cell: &Arc<Cell>, bytes: usize) {
        self.built.fetch_add(1, Ordering::Relaxed);
        let mut ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        Self::prune_dead(&mut ring);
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
                ring.bytes = ring.bytes.saturating_sub(old.bytes);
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
        let cell = self.cell(Source::Line(Arc::downgrade(line)), Some(thread.as_str()))?;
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
        let cell = self.cell(Source::Item(Arc::downgrade(item)), Some(thread.as_str()))?;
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
        let matches_source = std::ptr::eq(card, source.as_ref()) || card == source.as_ref();
        let built = self.built(&cell, || {
            here = true;
            let frame = CardChangedFrame {
                kind: "card_changed",
                sub_id: "",
                card,
            };
            let shared = SharedFrame::new(&frame)?;
            let (bytes, kept) = if matches_source {
                (shared.len(), CachedCard::MatchesSource)
            } else {
                (2 * shared.len(), CachedCard::Custom(Box::new(card.clone())))
            };
            Some(Built {
                bytes,
                frame: shared,
                card: Some(kept),
            })
        })?;
        let same = here
            || match built.card.as_ref() {
                Some(CachedCard::MatchesSource) => matches_source,
                Some(CachedCard::Custom(kept)) => kept.as_ref() == card,
                None => false,
            };
        same.then(|| built.frame.clone())
    }

    /// The `bot_changed` frame of `bot`.
    pub(super) fn bot(&self, bot: &Arc<goat2_contracts::BotProfile>) -> Option<SharedFrame> {
        let cell = self.cell(Source::Bot(Arc::downgrade(bot)), None)?;
        let built = self.built(&cell, || {
            let shared = SharedFrame::new(&BotChangedFrame {
                kind: "bot_changed",
                sub_id: "",
                bot,
            })?;
            Some(Built {
                bytes: shared.len(),
                frame: shared,
                card: None,
            })
        })?;
        Some(built.frame.clone())
    }

    /// The `bot_work_changed` frame of `(bot_id, rows)`.
    pub(super) fn bot_work(
        &self,
        bot_id: &BotId,
        rows: &Arc<Vec<goat2_contracts::BotWorkRow>>,
    ) -> Option<SharedFrame> {
        let cell = self.cell(Source::BotWork(Arc::downgrade(rows)), Some(bot_id.as_str()))?;
        let built = self.built(&cell, || {
            let shared = SharedFrame::new(&BotWorkChangedFrame {
                kind: "bot_work_changed",
                sub_id: "",
                bot_id,
                rows,
            })?;
            Some(Built {
                bytes: shared.len(),
                frame: shared,
                card: None,
            })
        })?;
        Some(built.frame.clone())
    }

    /// The `proactive_changed` frame of `status`.
    pub(super) fn proactive(
        &self,
        status: &Arc<goat2_contracts::ProactiveStatusSnapshot>,
    ) -> Option<SharedFrame> {
        let cell = self.cell(Source::Proactive(Arc::downgrade(status)), None)?;
        let built = self.built(&cell, || {
            let shared = SharedFrame::new(&ProactiveChangedFrame {
                kind: "proactive_changed",
                sub_id: "",
                status,
            })?;
            Some(Built {
                bytes: shared.len(),
                frame: shared,
                card: None,
            })
        })?;
        Some(built.frame.clone())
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

/// Like [send_card], borrowing `source` directly without cloning `ThreadCard` when the broadcast
/// card needs no local overlay mutation (remote cards).
pub(super) fn send_card_ref(
    wires: &FanoutWires,
    tx: &Tx,
    sub_id: &str,
    source: &Arc<goat2_contracts::ThreadCard>,
) {
    match wires.card(source, source.as_ref()) {
        Some(frame) => send_shared(tx, sub_id, &frame),
        None => send(
            tx,
            CardChangedFrame {
                kind: "card_changed",
                sub_id,
                card: source.as_ref(),
            },
        ),
    }
}

/// A live `bot_changed` serialized once for all subscribers of `bot`.
pub(super) fn send_bot_changed(
    wires: &FanoutWires,
    tx: &Tx,
    sub_id: &str,
    bot: &Arc<goat2_contracts::BotProfile>,
) {
    match wires.bot(bot) {
        Some(frame) => send_shared(tx, sub_id, &frame),
        None => send(
            tx,
            BotChangedFrame {
                kind: "bot_changed",
                sub_id,
                bot: bot.as_ref(),
            },
        ),
    }
}

/// A live `bot_work_changed` serialized once for all subscribers of `rows`.
pub(super) fn send_bot_work_changed(
    wires: &FanoutWires,
    tx: &Tx,
    sub_id: &str,
    bot_id: &BotId,
    rows: &Arc<Vec<goat2_contracts::BotWorkRow>>,
) {
    match wires.bot_work(bot_id, rows) {
        Some(frame) => send_shared(tx, sub_id, &frame),
        None => send(
            tx,
            BotWorkChangedFrame {
                kind: "bot_work_changed",
                sub_id,
                bot_id,
                rows: rows.as_slice(),
            },
        ),
    }
}

/// A live `proactive_changed` serialized once for all subscribers of `status`.
pub(super) fn send_proactive_changed(
    wires: &FanoutWires,
    tx: &Tx,
    sub_id: &str,
    status: &Arc<goat2_contracts::ProactiveStatusSnapshot>,
) {
    match wires.proactive(status) {
        Some(frame) => send_shared(tx, sub_id, &frame),
        None => send(
            tx,
            ProactiveChangedFrame {
                kind: "proactive_changed",
                sub_id,
                status: status.as_ref(),
            },
        ),
    }
}

/// Latest-value shared frame cache for `watch`-backed feeds (`projects`, `settings`, `usage`,
/// `providers`): serializes each distinct snapshot once and hands out `SharedFrame` (`Arc<str>`)
/// to every subscriber instead of re-serializing per connected client.
pub(super) struct LatestShared<K> {
    slot: Mutex<Option<(K, SharedFrame)>>,
}

impl<K> Default for LatestShared<K> {
    fn default() -> Self {
        Self {
            slot: Mutex::new(None),
        }
    }
}

impl<K: PartialEq> LatestShared<K> {
    pub(super) fn get_or_build(
        &self,
        key: &K,
        clone_key: impl FnOnce() -> K,
        build: impl FnOnce() -> Option<SharedFrame>,
    ) -> Option<SharedFrame> {
        {
            let guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((cached_key, frame)) = guard.as_ref()
                && cached_key == key
            {
                return Some(frame.clone());
            }
        }
        let frame = build()?;
        let owned_key = clone_key();
        let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((cached_key, existing)) = guard.as_ref()
            && cached_key == &owned_key
        {
            return Some(existing.clone());
        }
        *guard = Some((owned_key, frame.clone()));
        Some(frame)
    }
}
