//! Per-socket FIFO queues. The reader supplies raw frames or decoded wire kinds
//! and a monotonic clock, and calls flush_due at the next pending deadline.
//!
//! Inside one queue, an append that continues the frame just before it (the same text item at the
//! next UTF-16 offset, or the same terminal attach) is folded into that frame, so the reader parses
//! one frame per stream per window. Folding never reaches past another frame or a barrier: a
//! barrier always empties the queue first.
//!
//! With an active scope (the socket ids and the thread a person is looking at), frames for other
//! threads and other sockets wait the longer offscreen window, and an offscreen status snapshot
//! (usage, VCS status, preview picture, agent cursor) replaces the older queued snapshot of the
//! same subject. Turn, terminal, error, approval and card frames are never replaced: a card's
//! transitions (a run ending, then another starting) each make the reader clean up.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BatcherStats {
    pub frames_in: u64,
    pub batches_out: u64,
    pub barrier_flushes: u64,
    pub size_flushes: u64,
    pub window_flushes: u64,
    /// Appends folded into the frame queued before them.
    pub merged_frames: u64,
    /// Offscreen status snapshots dropped because a newer one of the same subject arrived.
    pub superseded_frames: u64,
    /// Queues delivered at once because a scope change brought them into view.
    pub scope_flushes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CoalescedBatch {
    pub socket_id: String,
    pub generation: u64,
    pub frames: Vec<String>,
}

#[derive(Debug)]
struct Queued {
    text: String,
    /// The frame's top-level threadId, when it has a plain one.
    thread: Option<Box<str>>,
    /// Set only for an offscreen status snapshot: a newer frame with the same key replaces it.
    supersede: Option<Supersede>,
    /// A reset, caught-up or page marker: no snapshot is replaced across it, because the
    /// reader may act on the state it holds when the marker arrives.
    fence: bool,
}

#[derive(Debug)]
struct Supersede {
    key: Box<str>,
    /// (generation, sequence) for kinds that carry one: an older update never replaces a newer one.
    order: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Text,
    Terminal,
}

/// Where the next append of a stream frame starts, read from one frame's top-level members.
#[derive(Debug)]
struct StreamPart {
    kind: StreamKind,
    /// Every other member, key and raw value: two frames of one stream match here byte for byte.
    identity: String,
    /// text_append: the frame's offset. terminal_output: the cursor position.
    start: u64,
    /// text_append: offset plus the text's UTF-16 length. terminal_output: the cursor position.
    end: u64,
    epoch: u64,
    /// The raw string content (no quotes) of text or data.
    inner: Range<usize>,
    /// The raw cursor object of a terminal frame.
    cursor: Range<usize>,
    /// May join the frame before it. A replace append starts the stream again, and an ordinary
    /// append at offset 0 is checked by the reader against everything it holds, so neither joins.
    follows: bool,
    /// May take followers. An ordinary append at offset 0 may not: folded, a mismatching
    /// follower would replace the reader's stream instead of asking for a resync.
    head: bool,
}

/// The last queued frame, while it can still take the continuation of its stream.
#[derive(Debug)]
struct StreamTail {
    kind: StreamKind,
    identity: String,
    next: u64,
    epoch: u64,
    /// Byte index of the closing quote of the text or data value.
    close_quote: usize,
    cursor: Range<usize>,
}

impl StreamTail {
    fn new(part: &StreamPart) -> Self {
        Self {
            kind: part.kind,
            identity: part.identity.clone(),
            next: part.end,
            epoch: part.epoch,
            close_quote: part.inner.end,
            cursor: part.cursor.clone(),
        }
    }

    fn accepts(&self, part: &StreamPart) -> bool {
        part.follows
            && self.kind == part.kind
            && self.identity == part.identity
            && match self.kind {
                StreamKind::Text => part.start == self.next,
                StreamKind::Terminal => part.epoch == self.epoch && part.start >= self.next,
            }
    }

    /// Appends the follower's raw string content inside the queued frame's value. Raw JSON string
    /// bodies concatenate to the concatenation of their decoded texts, so the folded frame carries
    /// exactly the bytes of both. A terminal frame also takes the follower's cursor.
    fn merge(&mut self, last: &mut String, follower: &str, part: &StreamPart) {
        let inner = &follower[part.inner.clone()];
        if self.kind == StreamKind::Terminal {
            let cursor = &follower[part.cursor.clone()];
            if self.cursor.start > self.close_quote {
                last.replace_range(self.cursor.clone(), cursor);
                self.cursor =
                    self.cursor.start + inner.len()..self.cursor.start + inner.len() + cursor.len();
                last.insert_str(self.close_quote, inner);
                self.close_quote += inner.len();
            } else {
                last.insert_str(self.close_quote, inner);
                let old = self.cursor.len();
                last.replace_range(self.cursor.clone(), cursor);
                self.cursor.end = self.cursor.start + cursor.len();
                // The data value lies after the cursor, so close_quote >= cursor.end >= old.
                self.close_quote = self.close_quote - old + cursor.len() + inner.len();
            }
        } else {
            last.insert_str(self.close_quote, inner);
            self.close_quote += inner.len();
        }
        self.next = part.end;
    }
}

#[derive(Debug)]
struct Pending {
    deadline_ms: u64,
    bytes: usize,
    frames: Vec<Queued>,
    tail: Option<StreamTail>,
}

#[derive(Debug)]
struct ActiveScope {
    sockets: BTreeSet<String>,
    thread: Option<String>,
}

/// What the queue needs from a frame, read once before the frame moves into it.
#[derive(Debug, Default)]
struct FrameInfo {
    thread: Option<Box<str>>,
    supersede: Option<Supersede>,
    stream: Option<StreamPart>,
    fence: bool,
}

#[derive(Debug)]
pub struct CoalescedFrameBatcher {
    max_frames: usize,
    max_bytes: usize,
    window_ms: u64,
    offscreen_window_ms: u64,
    // Borrow socket IDs on the hot path. Allocate a key only when a queue starts.
    pending: BTreeMap<u64, BTreeMap<String, Pending>>,
    // None keeps the original queue-only mode free of delivery history.
    last_delivery_ms: Option<BTreeMap<u64, BTreeMap<String, u64>>>,
    // None: everything is in view and uses window_ms.
    scope: Option<ActiveScope>,
    now_ms: u64,
    stats: BatcherStats,
}

impl Default for CoalescedFrameBatcher {
    fn default() -> Self {
        Self::new(64, 256 * 1024, 16)
    }
}

fn barrier(kind: &str) -> bool {
    kind.starts_with("transport_")
        || matches!(
            kind,
            "phone_hello"
                | "ping"
                | "pong"
                | "command_result"
                | "error"
                | "phone_alert"
                | "computer_use_state"
                | "live_view_control_changed"
                | "notification_dismissed"
        )
}

fn batchable(kind: &str) -> bool {
    matches!(
        kind,
        "text_append"
            | "item_started"
            | "thread_event"
            | "thread_event_batch"
            | "thread_reset"
            | "thread_usage"
            | "thread_caught_up"
            | "card_changed"
            | "cards_changed"
            | "card_removed"
            | "cards_caught_up"
            | "cards_reset"
            | "card_page"
            | "fleet"
            | "fleet_summary"
            | "fleet_delta"
            | "fleet_usage"
            | "fleet_usage_delta"
            | "terminal_output"
            | "board_update"
            | "bot_changed"
            | "bot_work_changed"
            | "workspace_changed"
            | "preview_frame"
            | "agent_cursor"
            | "page"
            | "usage"
            | "inbox"
            | "attention"
            | "host_status"
            | "vcs_status_changed"
    )
}

fn texts(frames: Vec<Queued>) -> Vec<String> {
    frames.into_iter().map(|q| q.text).collect()
}

impl CoalescedFrameBatcher {
    pub fn new(max_frames: usize, max_bytes: usize, window_ms: u64) -> Self {
        Self {
            max_frames: max_frames.max(1),
            max_bytes: max_bytes.max(1),
            window_ms,
            offscreen_window_ms: window_ms,
            pending: BTreeMap::new(),
            last_delivery_ms: None,
            scope: None,
            now_ms: 0,
            stats: BatcherStats::default(),
        }
    }

    pub fn with_idle_fast_path(max_frames: usize, max_bytes: usize, window_ms: u64) -> Self {
        Self {
            last_delivery_ms: Some(BTreeMap::new()),
            ..Self::new(max_frames, max_bytes, window_ms)
        }
    }

    /// The window for frames outside the active scope; never shorter than the active window.
    /// It applies only while a scope is set.
    pub fn with_offscreen_window(mut self, offscreen_window_ms: u64) -> Self {
        self.offscreen_window_ms = offscreen_window_ms.max(self.window_ms);
        self
    }

    /// Frames of thread_id, and frames without a thread on one of socket_ids, use the active
    /// window; everything else waits the offscreen window. Queues holding a frame the new scope
    /// shows are delivered at once, in FIFO order.
    pub fn set_active_scope<I>(
        &mut self,
        socket_ids: I,
        thread_id: Option<String>,
        now_ms: u64,
    ) -> Vec<CoalescedBatch>
    where
        I: IntoIterator<Item = String>,
    {
        self.now_ms = now_ms;
        self.scope = Some(ActiveScope {
            sockets: socket_ids.into_iter().collect(),
            thread: thread_id,
        });
        let shown: Vec<(u64, String)> = self
            .pending
            .iter()
            .flat_map(|(&generation, sockets)| {
                sockets
                    .iter()
                    .filter(|(socket_id, queue)| {
                        queue
                            .frames
                            .iter()
                            .any(|f| self.is_active(socket_id, f.thread.as_deref()))
                    })
                    .map(move |(socket_id, _)| (generation, socket_id.clone()))
            })
            .collect();
        let mut out = Vec::with_capacity(shown.len());
        for (generation, socket_id) in shown {
            if let Some(batch) = self.flush_socket(&socket_id, generation) {
                self.stats.scope_flushes += 1;
                out.push(batch);
            }
        }
        out
    }

    /// Everything is in view again: no queue waits longer than the active window from now.
    pub fn clear_active_scope(&mut self, now_ms: u64) -> Vec<CoalescedBatch> {
        self.scope = None;
        let cap = now_ms.saturating_add(self.window_ms);
        for queue in self.pending.values_mut().flat_map(|s| s.values_mut()) {
            queue.deadline_ms = queue.deadline_ms.min(cap);
        }
        self.flush_due(now_ms)
    }

    fn is_active(&self, socket_id: &str, thread: Option<&str>) -> bool {
        let Some(scope) = &self.scope else {
            return true;
        };
        match (thread, scope.thread.as_deref()) {
            (Some(thread), Some(active)) => thread == active,
            _ => scope.sockets.contains(socket_id),
        }
    }

    fn record_delivery(&mut self, socket_id: &str, generation: u64) {
        if let Some(history) = &mut self.last_delivery_ms {
            let sockets = history.entry(generation).or_default();
            if let Some(last) = sockets.get_mut(socket_id) {
                *last = self.now_ms;
            } else {
                sockets.insert(socket_id.to_owned(), self.now_ms);
            }
        }
    }

    fn idle(&self, socket_id: &str, generation: u64, window_ms: u64) -> bool {
        let Some(history) = &self.last_delivery_ms else {
            return false;
        };
        !self
            .pending
            .get(&generation)
            .is_some_and(|s| s.contains_key(socket_id))
            && history
                .get(&generation)
                .and_then(|s| s.get(socket_id))
                .is_none_or(|last| self.now_ms.saturating_sub(*last) >= window_ms)
    }

    pub fn push_raw(
        &mut self,
        socket_id: &str,
        generation: u64,
        text: String,
        now_ms: u64,
    ) -> Vec<CoalescedBatch> {
        // Only known stream data may wait. New control kinds fail safe until classified.
        let view = parse_frame(&text);
        let kind = view.as_ref().and_then(|v| v.kind).unwrap_or_default();
        let is_barrier = barrier(if batchable(kind) {
            kind
        } else {
            "transport_unknown"
        });
        let info = match &view {
            Some(view) if !is_barrier => frame_info(&text, view),
            _ => FrameInfo::default(),
        };
        drop(view);
        self.push_classified(socket_id, generation, is_barrier, text, info, now_ms)
    }

    /// A barrier or an indivisible frame larger than the byte limit travels
    /// alone, immediately after any pending frames for this socket generation.
    pub fn push(
        &mut self,
        socket_id: &str,
        generation: u64,
        kind: &str,
        text: String,
        now_ms: u64,
    ) -> Vec<CoalescedBatch> {
        let is_barrier = barrier(kind);
        let info = if is_barrier {
            FrameInfo::default()
        } else {
            parse_frame(&text)
                .map(|view| frame_info(&text, &view))
                .unwrap_or_default()
        };
        self.push_classified(socket_id, generation, is_barrier, text, info, now_ms)
    }

    fn push_classified(
        &mut self,
        socket_id: &str,
        generation: u64,
        is_barrier: bool,
        text: String,
        info: FrameInfo,
        now_ms: u64,
    ) -> Vec<CoalescedBatch> {
        self.stats.frames_in += 1;
        let mut out = Vec::new();
        self.now_ms = now_ms;
        let active = self.is_active(socket_id, info.thread.as_deref());
        let window = if active {
            self.window_ms
        } else {
            self.offscreen_window_ms
        };
        if is_barrier || self.idle(socket_id, generation, window) {
            if is_barrier {
                self.stats.barrier_flushes += 1;
                out.extend(self.flush_socket(socket_id, generation));
            }
            self.record_delivery(socket_id, generation);
            self.stats.batches_out += 1;
            out.push(CoalescedBatch {
                socket_id: socket_id.to_owned(),
                generation,
                frames: vec![text],
            });
            return out;
        }

        let deadline = now_ms.saturating_add(window);
        let sockets = self.pending.entry(generation).or_default();
        let queue = if let Some(queue) = sockets.get_mut(socket_id) {
            let expired = now_ms >= queue.deadline_ms;
            if expired || text.len() > self.max_bytes.saturating_sub(queue.bytes) {
                if expired {
                    self.stats.window_flushes += 1;
                } else {
                    self.stats.size_flushes += 1;
                }
                self.stats.batches_out += 1;
                out.push(CoalescedBatch {
                    socket_id: socket_id.to_owned(),
                    generation,
                    frames: texts(std::mem::take(&mut queue.frames)),
                });
                queue.deadline_ms = deadline;
                queue.bytes = 0;
                queue.tail = None;
            } else {
                queue.deadline_ms = queue.deadline_ms.min(deadline);
            }
            queue
        } else {
            sockets
                .entry(socket_id.to_owned())
                .or_insert_with(|| Pending {
                    deadline_ms: deadline,
                    bytes: 0,
                    frames: Vec::new(),
                    tail: None,
                })
        };

        // Latest wins only offscreen, and only for status snapshots that carry their whole state.
        let supersede = if active { None } else { info.supersede };
        if let Some(new) = &supersede
            && let Some(at) = superseded(&queue.frames, new)
        {
            let old = queue.frames.remove(at);
            queue.bytes -= old.text.len();
            if at == queue.frames.len() {
                queue.tail = None;
            }
            self.stats.superseded_frames += 1;
        }

        let merged = match (&mut queue.tail, &info.stream, queue.frames.last_mut()) {
            (Some(tail), Some(part), Some(last)) if tail.accepts(part) => {
                let before = last.text.len();
                tail.merge(&mut last.text, &text, part);
                // A fold may shrink the frame (a shorter cursor text), so never subtract first.
                queue.bytes = queue.bytes + last.text.len() - before;
                true
            }
            _ => false,
        };
        if merged {
            self.stats.merged_frames += 1;
        } else {
            queue.tail = info
                .stream
                .as_ref()
                .filter(|part| part.head)
                .map(StreamTail::new);
            queue.bytes += text.len();
            queue.frames.push(Queued {
                text,
                thread: info.thread,
                supersede,
                fence: info.fence,
            });
        }
        let full = queue.frames.len() >= self.max_frames || queue.bytes >= self.max_bytes;
        let due = now_ms >= queue.deadline_ms;
        if full {
            self.stats.size_flushes += 1;
            out.extend(self.flush_socket(socket_id, generation));
        } else if due {
            self.stats.window_flushes += 1;
            out.extend(self.flush_socket(socket_id, generation));
        } else if !out.is_empty() {
            self.record_delivery(socket_id, generation);
        }
        out
    }

    pub fn flush_due(&mut self, now_ms: u64) -> Vec<CoalescedBatch> {
        self.now_ms = now_ms;
        let mut due = Vec::new();
        self.pending.retain(|&generation, sockets| {
            let expired = sockets.extract_if(.., |_, q| now_ms >= q.deadline_ms);
            due.extend(expired.map(|(socket_id, q)| CoalescedBatch {
                socket_id,
                generation,
                frames: texts(q.frames),
            }));
            !sockets.is_empty()
        });
        for batch in &due {
            self.record_delivery(&batch.socket_id, batch.generation);
        }
        self.stats.window_flushes += due.len() as u64;
        self.stats.batches_out += due.len() as u64;
        due
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.pending
            .values()
            .flat_map(|s| s.values())
            .map(|q| q.deadline_ms)
            .min()
    }

    /// Untimed explicit flushes use the latest caller-supplied clock sample.
    pub fn flush_all(&mut self) -> Vec<CoalescedBatch> {
        let mut batches = Vec::new();
        for (generation, sockets) in std::mem::take(&mut self.pending) {
            for (socket_id, queue) in sockets {
                self.record_delivery(&socket_id, generation);
                batches.push(CoalescedBatch {
                    socket_id,
                    generation,
                    frames: texts(queue.frames),
                });
            }
        }
        self.stats.batches_out += batches.len() as u64;
        batches
    }

    fn take(&mut self, socket_id: &str, generation: u64) -> Option<CoalescedBatch> {
        let sockets = self.pending.get_mut(&generation)?;
        let (socket_id, queue) = sockets.remove_entry(socket_id)?;
        if sockets.is_empty() {
            self.pending.remove(&generation);
        }
        Some(CoalescedBatch {
            socket_id,
            generation,
            frames: texts(queue.frames),
        })
    }

    pub fn flush_socket(&mut self, socket_id: &str, generation: u64) -> Option<CoalescedBatch> {
        let batch = self.take(socket_id, generation)?;
        self.stats.batches_out += 1;
        self.record_delivery(socket_id, generation);
        Some(batch)
    }

    fn forget(&mut self, socket_id: &str, generation: u64) {
        if let Some(history) = &mut self.last_delivery_ms
            && let Some(sockets) = history.get_mut(&generation)
        {
            sockets.remove(socket_id);
            if sockets.is_empty() {
                history.remove(&generation);
            }
        }
    }

    pub fn finish_socket(&mut self, socket_id: &str, generation: u64) -> Option<CoalescedBatch> {
        self.forget(socket_id, generation);
        let batch = self.take(socket_id, generation)?;
        self.stats.batches_out += 1;
        Some(batch)
    }

    pub fn drop_socket(&mut self, socket_id: &str, generation: u64) {
        self.forget(socket_id, generation);
        self.take(socket_id, generation);
    }

    pub fn stats(&self) -> BatcherStats {
        self.stats
    }
}

/// A validated JSON object: its top-level type tag and every top-level member as (key, raw value).
struct FrameView<'a> {
    kind: Option<&'a str>,
    members: Vec<(&'a str, &'a str)>,
}

impl<'a> FrameView<'a> {
    /// The member's raw value when the key appears exactly once.
    fn one(&self, key: &str) -> Option<&'a str> {
        let mut found = self.members.iter().filter(|(k, _)| *k == key);
        let (_, value) = found.next()?;
        found.next().is_none().then_some(*value)
    }

    fn has(&self, key: &str) -> bool {
        self.members.iter().any(|(k, _)| *k == key)
    }

    /// Every member except the skipped keys, in order, as one comparable string. Raw JSON never
    /// holds an unescaped NUL, so NUL separates the parts without ambiguity.
    fn identity(&self, skip: &[&str]) -> String {
        let mut out = String::new();
        for (key, value) in &self.members {
            if !skip.contains(key) {
                out.push_str(key);
                out.push('\0');
                out.push_str(value);
                out.push('\0');
            }
        }
        out
    }
}

fn parse_frame(text: &str) -> Option<FrameView<'_>> {
    let mut json = Json(text);
    json.space();
    if !json.eat("{") {
        return None;
    }
    let mut kind = None;
    let mut members = Vec::with_capacity(8);
    json.members(0, true, &mut kind, Some(&mut members))?;
    json.space();
    json.0.is_empty().then_some(FrameView { kind, members })
}

fn span(text: &str, part: &str) -> Range<usize> {
    let start = part.as_ptr() as usize - text.as_ptr() as usize;
    start..start + part.len()
}

/// The body of a validated raw JSON string.
fn string_body(raw: &str) -> Option<&str> {
    raw.strip_prefix('"')?.strip_suffix('"')
}

fn plain_string(raw: &str) -> Option<&str> {
    string_body(raw).filter(|s| !s.contains('\\'))
}

fn plain_u64(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

/// UTF-16 length of the decoded text of a validated raw JSON string body: each escape is one code
/// unit (a surrogate pair is two \u escapes).
fn escaped_utf16_len(body: &str) -> u64 {
    let mut units = 0u64;
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if chars.next() == Some('u') {
                chars.nth(3);
            }
            units += 1;
        } else {
            units += c.len_utf16() as u64;
        }
    }
    units
}

/// The queued snapshot the new one replaces: the newest with the same key, searched back only to
/// the last fence, and only when the new one is not older.
fn superseded(frames: &[Queued], new: &Supersede) -> Option<usize> {
    for (at, frame) in frames.iter().enumerate().rev() {
        if let Some(old) = &frame.supersede
            && old.key == new.key
        {
            return match (old.order, new.order) {
                (Some(old), Some(new)) if new < old => None,
                _ => Some(at),
            };
        }
        if frame.fence {
            return None;
        }
    }
    None
}

fn fence(kind: &str) -> bool {
    matches!(
        kind,
        "thread_reset"
            | "thread_caught_up"
            | "cards_reset"
            | "cards_caught_up"
            | "cards_changed"
            | "card_removed"
            | "card_page"
            | "page"
    )
}

fn frame_info(text: &str, view: &FrameView<'_>) -> FrameInfo {
    FrameInfo {
        thread: view.one("threadId").and_then(plain_string).map(Box::from),
        supersede: supersede_key(view),
        stream: stream_part(text, view),
        fence: view.kind.is_some_and(fence),
    }
}

fn stream_part(text: &str, view: &FrameView<'_>) -> Option<StreamPart> {
    match view.kind? {
        "text_append" => {
            let offset = plain_u64(view.one("offset")?)?;
            let body = string_body(view.one("text")?)?;
            let replace = match view.members.iter().filter(|(k, _)| *k == "replace").count() {
                0 => false,
                1 if view.one("replace") == Some("true") => true,
                _ => return None,
            };
            Some(StreamPart {
                kind: StreamKind::Text,
                identity: view.identity(&["offset", "text", "replace"]),
                start: offset,
                end: offset.checked_add(escaped_utf16_len(body))?,
                epoch: 0,
                inner: span(text, body),
                cursor: 0..0,
                follows: !replace && offset > 0,
                head: replace || offset > 0,
            })
        }
        "terminal_output" => {
            // A gap or a reset makes the reader start over: such a frame neither joins nor takes followers.
            if view.has("gap") || view.has("reset") {
                return None;
            }
            let cursor = view.one("cursor")?;
            let fields = parse_frame(cursor)?;
            if fields.kind.is_some() || fields.members.len() != 2 {
                return None;
            }
            let epoch = plain_u64(fields.one("epoch")?)?;
            let position = plain_u64(fields.one("position")?)?;
            let body = string_body(view.one("data")?)?;
            Some(StreamPart {
                kind: StreamKind::Terminal,
                identity: view.identity(&["cursor", "data"]),
                start: position,
                end: position,
                epoch,
                inner: span(text, body),
                cursor: span(text, cursor),
                follows: true,
                head: true,
            })
        }
        _ => None,
    }
}

/// The subject of a status snapshot whose newest copy replaces older ones: the kind and every
/// member except the payload, plus the snapshot owner for an agent cursor. None for everything
/// else, a preview event that is not a picture, and a frame without its payload.
fn supersede_key(view: &FrameView<'_>) -> Option<Supersede> {
    let kind = view.kind?;
    let payload: &[&str] = match kind {
        "usage" | "agent_cursor" => &["snapshot"],
        "thread_usage" => &["usage", "updatedAt"],
        "vcs_status_changed" => &["revision", "status"],
        "preview_frame" => &["event"],
        _ => return None,
    };
    let mut key = view.identity(payload);
    for member in payload {
        view.one(member)?;
    }
    let mut order = None;
    match kind {
        "preview_frame" => {
            (parse_frame(view.one("event")?)?.kind == Some("frame")).then_some(())?;
        }
        "agent_cursor" => {
            // One cursor per owner and target; generation and sequence order its updates.
            let snapshot = parse_frame(view.one("snapshot")?)?;
            let owner = parse_frame(snapshot.one("identity")?)?;
            key.push_str("identity\0");
            key.push_str(&owner.identity(&["generation", "sequence"]));
            order = Some((
                plain_u64(owner.one("generation")?)?,
                plain_u64(owner.one("sequence")?)?,
            ));
        }
        _ => {}
    }
    Some(Supersede {
        key: key.into_boxed_str(),
        order,
    })
}

/// Borrow the unescaped top-level tag. Validate the entire frame so even a
/// truncated payload after a valid tag takes the immediate delivery path.
pub fn extract_frame_type(text: &str) -> &str {
    let mut json = Json(text);
    json.space();
    if !json.eat("{") {
        return "";
    }
    let mut kind = None;
    if json.members(0, true, &mut kind, None).is_none() {
        return "";
    }
    json.space();
    if json.0.is_empty() {
        kind.unwrap_or_default()
    } else {
        ""
    }
}

// The core has no runtime JSON dependency. Keep only a borrowed suffix and
// bound nesting so inspecting untrusted input never needs a heap stack.
struct Json<'a>(&'a str);

impl<'a> Json<'a> {
    fn space(&mut self) {
        self.0 = self.0.trim_start_matches([' ', '\t', '\r', '\n']);
    }

    fn eat(&mut self, token: &str) -> bool {
        if let Some(rest) = self.0.strip_prefix(token) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    /// At depth 0, top collects every member as (key, raw value).
    fn members(
        &mut self,
        depth: u8,
        object: bool,
        kind: &mut Option<&'a str>,
        mut top: Option<&mut Vec<(&'a str, &'a str)>>,
    ) -> Option<()> {
        let end = if object { "}" } else { "]" };
        self.space();
        if self.eat(end) {
            return Some(());
        }
        loop {
            self.space();
            let mut key = None;
            let tag = if object {
                let name = self.string(depth == 0)?;
                self.space();
                self.eat(":").then_some(())?;
                self.space();
                key = Some(name);
                depth == 0 && name == "type"
            } else {
                false
            };
            let value = self.0;
            if tag {
                if kind.is_some() {
                    return None;
                }
                *kind = Some(self.string(true)?);
            } else if self.eat("{") {
                (depth < 64).then_some(())?;
                self.members(depth + 1, true, kind, None)?;
            } else if self.eat("[") {
                (depth < 64).then_some(())?;
                self.members(depth + 1, false, kind, None)?;
            } else if self.0.starts_with('"') {
                self.string(false)?;
            } else if !(self.eat("true") || self.eat("false") || self.eat("null")) {
                self.number()?;
            }
            if let (Some(top), Some(key)) = (top.as_deref_mut(), key) {
                top.push((key, &value[..value.len() - self.0.len()]));
            }
            self.space();
            if self.eat(end) {
                return Some(());
            }
            self.eat(",").then_some(())?;
        }
    }

    fn string(&mut self, plain: bool) -> Option<&'a str> {
        self.eat("\"").then_some(())?;
        let start = self.0;
        loop {
            let n = self
                .0
                .bytes()
                .position(|b| matches!(b, b'"' | b'\\' | 0..=31))?;
            self.0 = &self.0[n..];
            if self.eat("\"") {
                return Some(&start[..start.len() - self.0.len() - 1]);
            }
            if plain || !self.eat("\\") {
                return None;
            }
            if self.eat("u") {
                match self.hex()? {
                    0xd800..=0xdbff => {
                        self.eat("\\u").then_some(())?;
                        (0xdc00..=0xdfff).contains(&self.hex()?).then_some(())?;
                    }
                    0xdc00..=0xdfff => return None,
                    _ => {}
                }
            } else {
                self.0 = self
                    .0
                    .strip_prefix(['"', '\\', '/', 'b', 'f', 'n', 'r', 't'])?;
            }
        }
    }

    fn hex(&mut self) -> Option<u16> {
        let digits = self.0.get(..4)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.0 = &self.0[4..];
        u16::from_str_radix(digits, 16).ok()
    }

    fn digits(&mut self) -> Option<()> {
        let len = self.0.len();
        self.0 = self.0.trim_start_matches(|c: char| c.is_ascii_digit());
        (len != self.0.len()).then_some(())
    }

    fn number(&mut self) -> Option<()> {
        self.eat("-");
        if !self.eat("0") {
            self.digits()?;
        }
        if self.eat(".") {
            self.digits()?;
        }
        if self.eat("e") || self.eat("E") {
            if !self.eat("-") {
                self.eat("+");
            }
            self.digits()?;
        }
        Some(())
    }
}
