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

mod coalesce;

use std::collections::{BTreeMap, BTreeSet};

use coalesce::{FrameInfo, StreamTail, Supersede, frame_info, parse_frame, superseded};

pub use coalesce::extract_frame_type;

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
        Self::new(64, 256 * 1024, Self::DEFAULT_ACTIVE_WINDOW_MS)
    }
}

impl CoalescedFrameBatcher {
    /// Default active-scope frame batching window (~1 frame at 60 Hz) so transport batching does
    /// not stack a second 48 ms coalescing delay ahead of [`ThreadSessionCoalescer`].
    pub const DEFAULT_ACTIVE_WINDOW_MS: u64 = 16;
}

fn barrier(kind: &str) -> bool {
    kind.starts_with("transport_")
        || matches!(
            kind,
            "phone_hello"
                | "ping"
                | "pong"
                | "client_pong"
                | "command_result"
                | "error"
                | "phone_alert"
                | "push_seal_key"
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
            | "thread_live_work"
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
