//! In-memory-only ephemeral final window screenshot controller.
//!
//! Guarantees:
//! - Zero disk writes (strictly RAM-backed).
//! - Single-use consumption + short TTL expiry (default 15 s).
//! - Never populates `bound.screenshots`, `bound.latest_screenshot`, or `bound.last_screenshot_hash`,
//!   so `cached_zoom` can never crop or reuse an ephemeral frame.
//! - Immediately purged on turn end, emergency stop, disable, screen lock, privacy refusal,
//!   target unbind, or shutdown.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use goat2_contracts::ThreadId;

use crate::screen::app_port::AppImage;

/// Default TTL for an unconsumed ephemeral final screenshot (15 seconds).
pub const DEFAULT_EPHEMERAL_TTL: Duration = Duration::from_secs(15);
/// Maximum ephemeral frames retained concurrently across all threads.
const MAX_EPHEMERAL_FRAMES: usize = 16;

#[derive(Debug, Clone)]
pub struct EphemeralWindowFrame {
    pub thread_id: ThreadId,
    pub pid: u64,
    pub window_id: u64,
    pub captured_at_ms: i64,
    pub image: AppImage,
}

#[derive(Debug)]
struct StoredEphemeral {
    frame: EphemeralWindowFrame,
    expires_at: Instant,
}

/// Strictly in-memory store for single-use ephemeral final window screenshots.
#[derive(Debug)]
pub struct EphemeralScreenshotStore {
    ttl: Duration,
    frames: HashMap<(ThreadId, u64), StoredEphemeral>,
}

impl Default for EphemeralScreenshotStore {
    fn default() -> Self {
        Self::new(DEFAULT_EPHEMERAL_TTL)
    }
}

impl EphemeralScreenshotStore {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            frames: HashMap::new(),
        }
    }

    /// Stores a redacted, privacy-approved ephemeral frame in memory (replacing any earlier frame
    /// for `(thread_id, window_id)`).
    pub fn put(&mut self, frame: EphemeralWindowFrame, now: Instant) {
        self.evict_expired(now);
        if self.frames.len() >= MAX_EPHEMERAL_FRAMES
            && !self
                .frames
                .contains_key(&(frame.thread_id.clone(), frame.window_id))
            && let Some(oldest_key) = self
                .frames
                .iter()
                .min_by_key(|(_, v)| v.expires_at)
                .map(|(k, _)| k.clone())
        {
            self.frames.remove(&oldest_key);
        }
        let key = (frame.thread_id.clone(), frame.window_id);
        self.frames.insert(
            key,
            StoredEphemeral {
                frame,
                expires_at: now + self.ttl,
            },
        );
    }

    /// Single-use consume: returns the frame once if unexpired, then immediately removes it.
    pub fn take(
        &mut self,
        thread_id: &ThreadId,
        window_id: u64,
        now: Instant,
    ) -> Option<EphemeralWindowFrame> {
        self.evict_expired(now);
        self.frames
            .remove(&(thread_id.clone(), window_id))
            .map(|s| s.frame)
    }

    pub fn purge_window(&mut self, thread_id: &ThreadId, window_id: u64) {
        self.frames.remove(&(thread_id.clone(), window_id));
    }

    pub fn purge_thread(&mut self, thread_id: &ThreadId) {
        self.frames.retain(|(t, _), _| t != thread_id);
    }

    pub fn purge_all(&mut self) {
        self.frames.clear();
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    fn evict_expired(&mut self, now: Instant) {
        self.frames.retain(|_, v| v.expires_at > now);
    }
}

/// True when caller observe/screenshot args request an ephemeral final window screenshot.
pub fn requests_ephemeral_screenshot(args: &serde_json::Map<String, serde_json::Value>) -> bool {
    args.get("ephemeral") == Some(&serde_json::Value::Bool(true))
        || args.get("final_ephemeral") == Some(&serde_json::Value::Bool(true))
        || args.get("finalEphemeral") == Some(&serde_json::Value::Bool(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_frame(thread: &str, wid: u64) -> EphemeralWindowFrame {
        EphemeralWindowFrame {
            thread_id: ThreadId(thread.into()),
            pid: 42,
            window_id: wid,
            captured_at_ms: 1_700_000_000_000,
            image: AppImage {
                image_ref: format!("ephemeral-{wid}"),
                mime_type: "image/jpeg",
                bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
            },
        }
    }

    #[test]
    fn single_use_ttl_and_lifecycle_purge() {
        let t0 = Instant::now();
        let mut store = EphemeralScreenshotStore::new(Duration::from_secs(5));
        let tid = ThreadId("thr_1".into());
        store.put(sample_frame("thr_1", 7), t0);
        assert_eq!(store.len(), 1);

        // Single-use consume returns once, then gone.
        let taken = store.take(&tid, 7, t0 + Duration::from_secs(1)).unwrap();
        assert_eq!(taken.image.image_ref, "ephemeral-7");
        assert!(store.take(&tid, 7, t0 + Duration::from_secs(1)).is_none());

        // TTL expiry purges frame automatically.
        store.put(sample_frame("thr_1", 8), t0);
        assert!(store.take(&tid, 8, t0 + Duration::from_secs(6)).is_none());

        // purge_all clears everything immediately.
        store.put(sample_frame("thr_1", 9), t0);
        store.purge_all();
        assert!(store.is_empty());
    }
}
