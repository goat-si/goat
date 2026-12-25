//! In-memory-only ephemeral final window screenshot controller.
//!
//! Guarantees:
//! - Zero disk writes (strictly RAM-backed).
//! - Single-use consumption + short TTL expiry (default 15 s).
//! - Never populates `bound.screenshots`, `bound.latest_screenshot`, or `bound.last_screenshot_hash`,
//!   so `cached_zoom` can never crop or reuse an ephemeral frame.
//! - A finished run's last picture moves to a separate shelf (60 s, 16 MiB, taken once) for the app.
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
/// How long the last picture of a finished run waits for the app to fetch it.
pub const FINAL_FRAME_TTL: Duration = Duration::from_secs(60);
/// Bytes all waiting last pictures may take together.
pub const FINAL_FRAME_BYTES: usize = 16 * 1024 * 1024;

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
    /// The last picture of each thread's finished run, one per thread, taken once.
    finals: HashMap<ThreadId, StoredEphemeral>,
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
            finals: HashMap::new(),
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

    /// Moves the picture just stored for this window to the finished-run shelf. The oldest pictures go
    /// when the shelf is over its byte limit; one that is larger alone is not kept.
    pub fn shelve_final(&mut self, thread_id: &ThreadId, window_id: u64, now: Instant) -> bool {
        self.evict_expired(now);
        self.finals.remove(thread_id);
        let Some(frame) = self.take(thread_id, window_id, now) else {
            return false;
        };
        if frame.image.bytes.len() > FINAL_FRAME_BYTES {
            return false;
        }
        self.finals.insert(
            thread_id.clone(),
            StoredEphemeral {
                frame,
                expires_at: now + FINAL_FRAME_TTL,
            },
        );
        while self.final_bytes() > FINAL_FRAME_BYTES {
            let oldest = self
                .finals
                .iter()
                .filter(|(thread, _)| *thread != thread_id)
                .min_by_key(|(_, stored)| stored.expires_at)
                .map(|(thread, _)| thread.clone());
            let Some(oldest) = oldest else { break };
            self.finals.remove(&oldest);
        }
        true
    }

    fn final_bytes(&self) -> usize {
        self.finals
            .values()
            .map(|stored| stored.frame.image.bytes.len())
            .sum()
    }

    /// Single-use, like [Self::take].
    pub fn take_final(
        &mut self,
        thread_id: &ThreadId,
        now: Instant,
    ) -> Option<EphemeralWindowFrame> {
        self.evict_expired(now);
        self.finals.remove(thread_id).map(|stored| stored.frame)
    }

    pub fn forget_final(&mut self, thread_id: &ThreadId) {
        self.finals.remove(thread_id);
    }

    pub fn purge_window(&mut self, thread_id: &ThreadId, window_id: u64) {
        self.frames.remove(&(thread_id.clone(), window_id));
    }

    pub fn purge_thread(&mut self, thread_id: &ThreadId) {
        self.frames.retain(|(t, _), _| t != thread_id);
    }

    pub fn purge_all(&mut self) {
        self.frames.clear();
        self.finals.clear();
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    fn evict_expired(&mut self, now: Instant) {
        self.frames.retain(|_, v| v.expires_at > now);
        self.finals.retain(|_, v| v.expires_at > now);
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
    fn finished_run_pictures_share_16_mib_and_the_oldest_goes_first() {
        let t0 = Instant::now();
        let mut store = EphemeralScreenshotStore::default();
        let mut shelve = |thread: &str, mib: usize, after: u64| {
            let now = t0 + Duration::from_secs(after);
            let mut frame = sample_frame(thread, 7);
            frame.image.bytes = vec![0; mib * 1024 * 1024];
            store.put(frame, now);
            store.shelve_final(&ThreadId(thread.into()), 7, now)
        };
        assert!(shelve("a", 6, 0) && shelve("b", 6, 1) && shelve("c", 6, 2));
        assert!(!shelve("d", 17, 3), "larger than the whole shelf");
        let now = t0 + Duration::from_secs(4);
        assert!(store.take_final(&ThreadId("a".into()), now).is_none());
        assert!(store.take_final(&ThreadId("b".into()), now).is_some());
        assert!(store.take_final(&ThreadId("b".into()), now).is_none());
        let late = t0 + Duration::from_secs(2) + FINAL_FRAME_TTL;
        assert!(store.take_final(&ThreadId("c".into()), late).is_none());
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
