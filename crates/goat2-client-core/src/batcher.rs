//! Per-socket FIFO queues. The reader supplies raw frames or decoded wire kinds
//! and a monotonic clock, and calls flush_due at the next pending deadline.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BatcherStats {
    pub frames_in: u64,
    pub batches_out: u64,
    pub barrier_flushes: u64,
    pub size_flushes: u64,
    pub window_flushes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CoalescedBatch {
    pub socket_id: String,
    pub generation: u64,
    pub frames: Vec<String>,
}

#[derive(Debug)]
struct Pending {
    first_ms: u64,
    bytes: usize,
    frames: Vec<String>,
}

#[derive(Debug)]
pub struct CoalescedFrameBatcher {
    max_frames: usize,
    max_bytes: usize,
    window_ms: u64,
    // Borrow socket IDs on the hot path. Allocate a key only when a queue starts.
    pending: BTreeMap<u64, BTreeMap<String, Pending>>,
    // None keeps the original queue-only mode free of delivery history.
    last_delivery_ms: Option<BTreeMap<u64, BTreeMap<String, u64>>>,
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

impl CoalescedFrameBatcher {
    pub fn new(max_frames: usize, max_bytes: usize, window_ms: u64) -> Self {
        Self {
            max_frames: max_frames.max(1),
            max_bytes: max_bytes.max(1),
            window_ms,
            pending: BTreeMap::new(),
            last_delivery_ms: None,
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

    fn idle(&self, socket_id: &str, generation: u64) -> bool {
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
                .is_none_or(|last| self.now_ms.saturating_sub(*last) >= self.window_ms)
    }

    pub fn push_raw(
        &mut self,
        socket_id: &str,
        generation: u64,
        text: String,
        now_ms: u64,
    ) -> Vec<CoalescedBatch> {
        // Only known stream data may wait. New control kinds fail safe until classified.
        let kind = extract_frame_type(&text);
        let batchable = matches!(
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
        );
        let is_barrier = barrier(if batchable { kind } else { "transport_unknown" });
        self.push_classified(socket_id, generation, is_barrier, text, now_ms)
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
        self.push_classified(socket_id, generation, barrier(kind), text, now_ms)
    }

    fn push_classified(
        &mut self,
        socket_id: &str,
        generation: u64,
        is_barrier: bool,
        text: String,
        now_ms: u64,
    ) -> Vec<CoalescedBatch> {
        self.stats.frames_in += 1;
        let mut out = Vec::new();
        self.now_ms = now_ms;
        if is_barrier || self.idle(socket_id, generation) {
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

        let sockets = self.pending.entry(generation).or_default();
        let queue = if let Some(queue) = sockets.get_mut(socket_id) {
            let expired = now_ms >= queue.first_ms.saturating_add(self.window_ms);
            if expired || text.len() > self.max_bytes - queue.bytes {
                if expired {
                    self.stats.window_flushes += 1;
                } else {
                    self.stats.size_flushes += 1;
                }
                self.stats.batches_out += 1;
                out.push(CoalescedBatch {
                    socket_id: socket_id.to_owned(),
                    generation,
                    frames: std::mem::take(&mut queue.frames),
                });
                queue.first_ms = now_ms;
                queue.bytes = 0;
            }
            queue
        } else {
            sockets
                .entry(socket_id.to_owned())
                .or_insert_with(|| Pending {
                    first_ms: now_ms,
                    bytes: 0,
                    frames: Vec::new(),
                })
        };
        queue.bytes += text.len();
        queue.frames.push(text);
        if queue.frames.len() >= self.max_frames || queue.bytes >= self.max_bytes {
            self.stats.size_flushes += 1;
            out.extend(self.flush_socket(socket_id, generation));
        } else if self.window_ms == 0 {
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
            let expired = sockets.extract_if(.., |_, q| {
                now_ms >= q.first_ms.saturating_add(self.window_ms)
            });
            due.extend(expired.map(|(socket_id, q)| CoalescedBatch {
                socket_id,
                generation,
                frames: q.frames,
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
            .map(|q| q.first_ms.saturating_add(self.window_ms))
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
                    frames: queue.frames,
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
            frames: queue.frames,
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

/// Borrow the unescaped top-level tag. Validate the entire frame so even a
/// truncated payload after a valid tag takes the immediate delivery path.
pub fn extract_frame_type(text: &str) -> &str {
    let mut json = Json(text);
    json.space();
    if !json.eat("{") {
        return "";
    }
    let mut kind = None;
    if json.members(0, true, &mut kind).is_none() {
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

    fn members(&mut self, depth: u8, object: bool, kind: &mut Option<&'a str>) -> Option<()> {
        let end = if object { "}" } else { "]" };
        self.space();
        if self.eat(end) {
            return Some(());
        }
        loop {
            self.space();
            let tag = if object {
                let key = self.string(depth == 0)?;
                self.space();
                self.eat(":").then_some(())?;
                self.space();
                depth == 0 && key == "type"
            } else {
                false
            };
            if tag {
                if kind.is_some() {
                    return None;
                }
                *kind = Some(self.string(true)?);
            } else if self.eat("{") {
                (depth < 64).then_some(())?;
                self.members(depth + 1, true, kind)?;
            } else if self.eat("[") {
                (depth < 64).then_some(())?;
                self.members(depth + 1, false, kind)?;
            } else if self.0.starts_with('"') {
                self.string(false)?;
            } else if !(self.eat("true") || self.eat("false") || self.eat("null")) {
                self.number()?;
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
