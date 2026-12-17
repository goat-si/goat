//! Per-socket FIFO queues. The reader supplies the already decoded wire kind
//! and a monotonic timestamp, and calls flush_due even when input goes quiet.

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
            stats: BatcherStats::default(),
        }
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
        self.stats.frames_in += 1;
        let mut out = Vec::new();
        if barrier(kind) {
            self.stats.barrier_flushes += 1;
            out.extend(self.flush_socket(socket_id, generation));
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
            let expired = now_ms.saturating_sub(queue.first_ms) >= self.window_ms;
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
        }
        out
    }

    pub fn flush_due(&mut self, now_ms: u64) -> Vec<CoalescedBatch> {
        let mut due = Vec::new();
        self.pending.retain(|&generation, sockets| {
            let expired = sockets.extract_if(.., |_, q| {
                now_ms.saturating_sub(q.first_ms) >= self.window_ms
            });
            due.extend(expired.map(|(socket_id, q)| CoalescedBatch {
                socket_id,
                generation,
                frames: q.frames,
            }));
            !sockets.is_empty()
        });
        self.stats.window_flushes += due.len() as u64;
        self.stats.batches_out += due.len() as u64;
        due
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
        Some(batch)
    }

    pub fn drop_socket(&mut self, socket_id: &str, generation: u64) {
        self.take(socket_id, generation);
    }

    pub fn stats(&self) -> BatcherStats {
        self.stats
    }
}
