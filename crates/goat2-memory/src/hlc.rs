//! Hybrid Logical Clock (HLC) for causal and deterministic LWW ordering across devices.

use std::cmp::Ordering;

use goat2_contracts::MemoryHlc;

/// Monotonic Hybrid Logical Clock state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HlcClock {
    pub last_ms: u64,
    pub last_c: u32,
}

impl HlcClock {
    pub fn new(last_ms: u64, last_c: u32) -> Self {
        Self { last_ms, last_c }
    }

    pub fn current(&self) -> MemoryHlc {
        MemoryHlc {
            ms: self.last_ms,
            c: self.last_c,
        }
    }

    /// Generates a strictly greater HLC timestamp for a local event at wall time `now_ms`.
    pub fn tick(&mut self, now_ms: u64) -> MemoryHlc {
        if now_ms > self.last_ms {
            self.last_ms = now_ms;
            self.last_c = 0;
        } else {
            self.last_c = self.last_c.saturating_add(1);
        }
        self.current()
    }

    /// Advances the local HLC upon observing a remote timestamp `remote` at wall time `now_ms`.
    pub fn observe(&mut self, remote: &MemoryHlc, now_ms: u64) -> MemoryHlc {
        let max_ms = now_ms.max(self.last_ms).max(remote.ms);
        if max_ms == self.last_ms && max_ms == remote.ms {
            self.last_c = self.last_c.max(remote.c).saturating_add(1);
        } else if max_ms == self.last_ms {
            self.last_c = self.last_c.saturating_add(1);
        } else if max_ms == remote.ms {
            self.last_c = remote.c.saturating_add(1);
        } else {
            self.last_c = 0;
        }
        self.last_ms = max_ms;
        self.current()
    }
}

/// Deterministic total ordering across devices: `(hlc.ms, hlc.c, origin)`.
pub fn compare_hlc_origin(
    a_hlc: &MemoryHlc,
    a_origin: &str,
    b_hlc: &MemoryHlc,
    b_origin: &str,
) -> Ordering {
    a_hlc
        .ms
        .cmp(&b_hlc.ms)
        .then_with(|| a_hlc.c.cmp(&b_hlc.c))
        .then_with(|| a_origin.cmp(b_origin))
}
