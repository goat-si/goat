//! 4-stage adaptive capture cadence and SHA-256 content deduplication.
//!
//! - Stage 0 (`Active`):   100 ms (10 fps) — immediately on content change or takeover input
//! - Stage 1 (`Warm`):     250 ms (4 fps)  — after 5 consecutive unchanged captures
//! - Stage 2 (`Idle`):   1,000 ms (1 fps)  — after 12 consecutive unchanged captures
//! - Stage 3 (`DeepIdle`): 2,500 ms (0.4 fps) — after 20 consecutive unchanged captures
//!
//! Deduplication NEVER swallows a privacy wipe (`PrivateWipe`): calling [`FrameDeduplicator::reset`]
//! clears the remembered digest so the first post-wipe frame is always delivered.

use std::time::Duration;

use sha2::{Digest, Sha256};

/// Consecutive unchanged frames before stepping down from Stage 0 -> Stage 1.
pub const WARM_THRESHOLD: u32 = 5;
/// Consecutive unchanged frames before stepping down from Stage 1 -> Stage 2.
pub const IDLE_THRESHOLD: u32 = 12;
/// Consecutive unchanged frames before stepping down from Stage 2 -> Stage 3.
pub const DEEP_IDLE_THRESHOLD: u32 = 20;

/// Four-stage adaptive cadence ladder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[repr(u8)]
pub enum CadenceStage {
    #[default]
    Active = 0,
    Warm = 1,
    Idle = 2,
    DeepIdle = 3,
}

impl CadenceStage {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn interval(self) -> Duration {
        match self {
            Self::Active => Duration::from_millis(100),
            Self::Warm => Duration::from_millis(250),
            Self::Idle => Duration::from_millis(1_000),
            Self::DeepIdle => Duration::from_millis(2_500),
        }
    }

    pub const fn from_unchanged_streak(streak: u32) -> Self {
        if streak >= DEEP_IDLE_THRESHOLD {
            Self::DeepIdle
        } else if streak >= IDLE_THRESHOLD {
            Self::Idle
        } else if streak >= WARM_THRESHOLD {
            Self::Warm
        } else {
            Self::Active
        }
    }
}

/// Outcome of evaluating a newly captured frame against the deduplicator + adaptive cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupDecision {
    /// Content changed (or first frame after join/wipe): transmit immediately and reset to Active.
    Changed { stage: CadenceStage },
    /// Content identical to previous frame: skip re-transmission and step down cadence.
    Duplicate {
        stage: CadenceStage,
        unchanged_streak: u32,
    },
}

/// SHA-256 content deduplicator paired with 4-stage adaptive cadence tracking.
#[derive(Debug, Default)]
pub struct AdaptiveCadence {
    last_digest: Option<[u8; 32]>,
    unchanged_streak: u32,
    stage: CadenceStage,
}

impl AdaptiveCadence {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn stage(&self) -> CadenceStage {
        self.stage
    }

    pub const fn interval(&self) -> Duration {
        self.stage.interval()
    }

    pub const fn unchanged_streak(&self) -> u32 {
        self.unchanged_streak
    }

    /// Observe a captured frame payload and decide whether to emit or suppress as duplicate.
    pub fn observe_payload(&mut self, payload: &[u8]) -> DedupDecision {
        let digest: [u8; 32] = Sha256::digest(payload).into();
        if self.last_digest == Some(digest) {
            self.unchanged_streak = self.unchanged_streak.saturating_add(1);
            self.stage = CadenceStage::from_unchanged_streak(self.unchanged_streak);
            DedupDecision::Duplicate {
                stage: self.stage,
                unchanged_streak: self.unchanged_streak,
            }
        } else {
            self.last_digest = Some(digest);
            self.unchanged_streak = 0;
            self.stage = CadenceStage::Active;
            DedupDecision::Changed { stage: self.stage }
        }
    }

    /// Human takeover input or explicit wake resets cadence immediately to Stage 0 (`Active`)
    /// without discarding the last digest (so identical pixels still dedup if nothing moved yet).
    pub fn wake_active(&mut self) {
        self.unchanged_streak = 0;
        self.stage = CadenceStage::Active;
    }

    /// Full reset on privacy wipe or new subscriber join so the next public frame always emits.
    pub fn reset(&mut self) {
        self.last_digest = None;
        self.unchanged_streak = 0;
        self.stage = CadenceStage::Active;
    }
}
