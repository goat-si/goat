//! The coalesced transport heartbeat.
//!
//! Every frame the native side hands to the engine counts as socket activity. The first frames after a quiet
//! spell signal at once (leading edge); frames within `activity_interval_ms` of the last signal are counted and
//! wait for the next frame after the interval or for `take_transport_activity`. The JavaScript watchdog therefore
//! hears about the socket at most one interval late, far inside its 60-90 s silence timeout.

use crate::records::TransportActivity;
use std::time::Instant;

/// Monotonic milliseconds. The engine reads time only to space heartbeats.
pub trait MonotonicClock: Send + Sync {
    fn now_ms(&self) -> u64;
}

/// `Instant`-based clock, counted from when the engine was built.
#[derive(Debug)]
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl MonotonicClock for SystemClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

#[derive(Debug, Default)]
pub(crate) struct ActivityState {
    pending_frames: u64,
    pending_bytes: u64,
    total_frames: u64,
    total_bytes: u64,
    sequence: u64,
    last_signal_ms: Option<u64>,
}

impl ActivityState {
    /// Count frames; returns a signal when one is due.
    pub(crate) fn record(
        &mut self,
        frames: u64,
        bytes: u64,
        now_ms: u64,
        interval_ms: u64,
    ) -> Option<TransportActivity> {
        if frames == 0 && bytes == 0 {
            return None;
        }
        self.pending_frames = self.pending_frames.saturating_add(frames);
        self.pending_bytes = self.pending_bytes.saturating_add(bytes);
        self.total_frames = self.total_frames.saturating_add(frames);
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        let due = self
            .last_signal_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= interval_ms);
        due.then(|| self.signal(now_ms))
    }

    /// The counted, unsignalled activity, if any.
    pub(crate) fn take(&mut self, now_ms: u64) -> Option<TransportActivity> {
        (self.pending_frames > 0 || self.pending_bytes > 0).then(|| self.signal(now_ms))
    }

    fn signal(&mut self, now_ms: u64) -> TransportActivity {
        self.sequence += 1;
        self.last_signal_ms = Some(now_ms);
        TransportActivity {
            sequence: self.sequence,
            frames: std::mem::take(&mut self.pending_frames),
            bytes: std::mem::take(&mut self.pending_bytes),
            total_frames: self.total_frames,
            total_bytes: self.total_bytes,
        }
    }
}
