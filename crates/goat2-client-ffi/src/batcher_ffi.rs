//! Synchronous socket batching. Callers supply monotonic milliseconds and
//! schedule a single wakeup at the earliest pending deadline.

use goat2_client_core::{CoalescedBatch, CoalescedFrameBatcher};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBatcherConfig {
    pub max_frames: u32,
    pub max_bytes: u32,
    pub window_ms: u64,
    pub idle_fast_path: bool,
}

#[uniffi::export]
pub fn default_frame_batcher_config() -> FfiBatcherConfig {
    FfiBatcherConfig {
        max_frames: 64,
        max_bytes: 256 * 1024,
        window_ms: 8,
        idle_fast_path: true,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFrameBatch {
    pub socket_id: String,
    pub generation: u64,
    pub frames: Vec<String>,
}

impl From<CoalescedBatch> for FfiFrameBatch {
    fn from(batch: CoalescedBatch) -> Self {
        Self {
            socket_id: batch.socket_id,
            generation: batch.generation,
            frames: batch.frames,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiBatcherStats {
    pub frames_in: u64,
    pub batches_out: u64,
    pub barrier_flushes: u64,
    pub size_flushes: u64,
    pub window_flushes: u64,
}

#[derive(uniffi::Object)]
pub struct FrameBatcherHandle {
    inner: Mutex<CoalescedFrameBatcher>,
}

impl FrameBatcherHandle {
    fn lock(&self) -> MutexGuard<'_, CoalescedFrameBatcher> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[uniffi::export]
impl FrameBatcherHandle {
    #[uniffi::constructor]
    pub fn new(config: FfiBatcherConfig) -> Arc<Self> {
        let build = if config.idle_fast_path {
            CoalescedFrameBatcher::with_idle_fast_path
        } else {
            CoalescedFrameBatcher::new
        };
        Arc::new(Self {
            inner: Mutex::new(build(
                config.max_frames as usize,
                config.max_bytes as usize,
                config.window_ms,
            )),
        })
    }

    pub fn push_frame(
        &self,
        socket_id: String,
        generation: u64,
        text: String,
        now_ms: u64,
    ) -> Vec<FfiFrameBatch> {
        let batches = self.lock().push_raw(&socket_id, generation, text, now_ms);
        batches.into_iter().map(Into::into).collect()
    }

    pub fn flush_due(&self, now_ms: u64) -> Vec<FfiFrameBatch> {
        let batches = self.lock().flush_due(now_ms);
        batches.into_iter().map(Into::into).collect()
    }

    pub fn flush_socket(&self, socket_id: String, generation: u64) -> Option<FfiFrameBatch> {
        self.lock()
            .flush_socket(&socket_id, generation)
            .map(Into::into)
    }

    pub fn finish_socket(&self, socket_id: String, generation: u64) -> Option<FfiFrameBatch> {
        self.lock()
            .finish_socket(&socket_id, generation)
            .map(Into::into)
    }

    pub fn flush_all(&self) -> Vec<FfiFrameBatch> {
        let batches = self.lock().flush_all();
        batches.into_iter().map(Into::into).collect()
    }

    pub fn drop_socket(&self, socket_id: String, generation: u64) {
        self.lock().drop_socket(&socket_id, generation);
    }

    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.lock().next_deadline_ms()
    }

    pub fn stats(&self) -> FfiBatcherStats {
        let stats = self.lock().stats();
        FfiBatcherStats {
            frames_in: stats.frames_in,
            batches_out: stats.batches_out,
            barrier_flushes: stats.barrier_flushes,
            size_flushes: stats.size_flushes,
            window_flushes: stats.window_flushes,
        }
    }
}
