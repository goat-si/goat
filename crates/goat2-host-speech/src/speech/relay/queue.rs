//! Strict per-session PCM16 backpressure queue feeding the transcription consumer.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

/// Result of attempting to push a PCM16 audio chunk into [PcmBackpressureQueue].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Accepted {
        buffered_bytes: usize,
    },
    Backpressure {
        buffered_bytes: usize,
        limit_bytes: usize,
        dropped_bytes: usize,
    },
    SessionEnding,
}

/// Next work item popped by the transcription consumer.
pub(super) enum QueueWork {
    Chunk {
        data: Vec<u8>,
        guard: InFlightChunkGuard,
    },
    Finish,
    Cancel,
}

struct QueueInner {
    chunks: VecDeque<Vec<u8>>,
    /// Exact total PCM16 bytes currently buffered (queued + currently processing in-flight).
    /// Invariant: `buffered_bytes <= limit_bytes` at all times.
    buffered_bytes: usize,
    high_water_bytes: usize,
    dropped_bytes_total: u64,
    finish_requested: bool,
    cancelled: bool,
}

/// Strictly bounded byte-accounting queue enforcing the 128 KiB PCM16 backpressure invariant.
pub struct PcmBackpressureQueue {
    limit_bytes: usize,
    inner: Mutex<QueueInner>,
    notify: Notify,
}

pub(super) struct InFlightChunkGuard {
    queue: Arc<PcmBackpressureQueue>,
    len: usize,
}

impl Drop for InFlightChunkGuard {
    fn drop(&mut self) {
        let mut inner = self.queue.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.buffered_bytes = inner.buffered_bytes.saturating_sub(self.len);
    }
}

impl PcmBackpressureQueue {
    pub fn new(limit_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            limit_bytes,
            inner: Mutex::new(QueueInner {
                chunks: VecDeque::new(),
                buffered_bytes: 0,
                high_water_bytes: 0,
                dropped_bytes_total: 0,
                finish_requested: false,
                cancelled: false,
            }),
            notify: Notify::new(),
        })
    }

    pub fn limit_bytes(&self) -> usize {
        self.limit_bytes
    }

    pub fn buffered_bytes(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .buffered_bytes
    }

    pub fn high_water_bytes(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .high_water_bytes
    }

    pub fn dropped_bytes_total(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .dropped_bytes_total
    }

    /// Attempts to enqueue a PCM16 chunk without ever exceeding `limit_bytes`.
    pub fn try_push(&self, chunk: Vec<u8>) -> EnqueueOutcome {
        let len = chunk.len();
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if inner.cancelled || inner.finish_requested {
            return EnqueueOutcome::SessionEnding;
        }
        let next = inner.buffered_bytes.checked_add(len);
        if next.is_none_or(|total| total > self.limit_bytes) {
            inner.dropped_bytes_total = inner.dropped_bytes_total.saturating_add(len as u64);
            return EnqueueOutcome::Backpressure {
                buffered_bytes: inner.buffered_bytes,
                limit_bytes: self.limit_bytes,
                dropped_bytes: len,
            };
        }
        let updated = next.expect("checked above");
        inner.buffered_bytes = updated;
        if updated > inner.high_water_bytes {
            inner.high_water_bytes = updated;
        }
        inner.chunks.push_back(chunk);
        drop(inner);
        self.notify.notify_one();
        EnqueueOutcome::Accepted {
            buffered_bytes: updated,
        }
    }

    /// Signals that no more PCM16 chunks will arrive and queued chunks should be drained to finish.
    pub fn request_finish(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.finish_requested = true;
        drop(inner);
        self.notify.notify_waiters();
    }

    /// Signals an immediate finish (e.g. on VAD end-of-speech), discarding any unread later audio
    /// already buffered in the queue so the next work item is `QueueWork::Finish`.
    pub fn request_finish_now(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.finish_requested = true;
        let queued_bytes: usize = inner.chunks.iter().map(Vec::len).sum();
        inner.chunks.clear();
        inner.buffered_bytes = inner.buffered_bytes.saturating_sub(queued_bytes);
        drop(inner);
        self.notify.notify_waiters();
    }

    /// Cancels the session immediately, discarding all unread queued chunks.
    pub fn cancel(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.cancelled = true;
        let queued_bytes: usize = inner.chunks.iter().map(Vec::len).sum();
        inner.chunks.clear();
        inner.buffered_bytes = inner.buffered_bytes.saturating_sub(queued_bytes);
        drop(inner);
        self.notify.notify_waiters();
    }

    pub(super) async fn next_work(self: &Arc<Self>) -> QueueWork {
        loop {
            let notified = self.notify.notified();
            {
                let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                if inner.cancelled {
                    return QueueWork::Cancel;
                }
                if let Some(chunk) = inner.chunks.pop_front() {
                    let len = chunk.len();
                    // Keep `len` accounted in `buffered_bytes` until `InFlightChunkGuard` drops
                    // after transcription finishes so queued + in-flight never exceeds limit_bytes.
                    return QueueWork::Chunk {
                        data: chunk,
                        guard: InFlightChunkGuard {
                            queue: self.clone(),
                            len,
                        },
                    };
                }
                if inner.finish_requested {
                    return QueueWork::Finish;
                }
            }
            notified.await;
        }
    }
}
