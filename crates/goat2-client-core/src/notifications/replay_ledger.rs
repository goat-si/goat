//! What a phone remembers about one push key: which sequence numbers it took (a 128-wide window behind the highest)
//! and which structural keys were cleared. Only an envelope that authenticated may change it.

use goat2_contracts::sealed_push::{SealedPushOp, SealedPushPayload, thread_level_key};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Width of the replay window.
pub const REPLAY_WINDOW: u64 = 128;
/// Cleared keys remembered at most; more than the window, so an alert old enough to outlive its clear is too old.
pub const MAX_CLEARED_KEYS: usize = 256;
/// How long after its lifetime an alert may still show: clocks differ, and a relay must not be able to hold one back
/// and ring it as new.
pub const STALE_SKEW_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayVerdict {
    Accept,
    Duplicate,
    TooOld,
    Invalid,
}

/// The window: bit k of the bitmap stands for highest - k.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayWindow {
    pub highest: u64,
    pub bitmap: u128,
}

impl ReplayWindow {
    pub fn take(&mut self, seq: u64) -> ReplayVerdict {
        if seq == 0 {
            return ReplayVerdict::Invalid;
        }
        if seq > self.highest {
            let delta = seq - self.highest;
            self.bitmap = if delta >= REPLAY_WINDOW {
                1
            } else {
                (self.bitmap << delta) | 1
            };
            self.highest = seq;
            return ReplayVerdict::Accept;
        }
        let offset = self.highest - seq;
        if offset >= REPLAY_WINDOW {
            return ReplayVerdict::TooOld;
        }
        let bit = 1u128 << offset;
        if self.bitmap & bit != 0 {
            return ReplayVerdict::Duplicate;
        }
        self.bitmap |= bit;
        ReplayVerdict::Accept
    }
}

/// What to do with an opened push.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushAdmission {
    /// Show the alert.
    Show,
    /// Remove the delivered alerts its structural key covers.
    Clear,
    /// Its thread or ask was cleared by a later push.
    AlreadyCleared,
    /// It is past its lifetime.
    Stale,
    Refused(ReplayVerdict),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushLedger {
    pub window: ReplayWindow,
    /// Structural key to the sequence number of its latest clear.
    pub cleared: BTreeMap<String, u64>,
}

impl PushLedger {
    /// Takes one authenticated push. The caller stores the ledger before it acts on the answer.
    pub fn admit(&mut self, payload: &SealedPushPayload, seq: u64, now_ms: i64) -> PushAdmission {
        let verdict = self.window.take(seq);
        if verdict != ReplayVerdict::Accept {
            return PushAdmission::Refused(verdict);
        }
        if payload.op == SealedPushOp::Clear {
            let at = self
                .cleared
                .entry(payload.structural_key.clone())
                .or_default();
            *at = (*at).max(seq);
            while self.cleared.len() > MAX_CLEARED_KEYS {
                let oldest = self.cleared.iter().min_by_key(|(_, at)| **at);
                let Some(key) = oldest.map(|(key, _)| key.clone()) else {
                    break;
                };
                self.cleared.remove(&key);
            }
            return PushAdmission::Clear;
        }
        let later = |key: &str| self.cleared.get(key).is_some_and(|at| *at > seq);
        if later(&payload.structural_key) || later(&thread_level_key(&payload.structural_key)) {
            return PushAdmission::AlreadyCleared;
        }
        let ends = payload
            .ts_ms
            .saturating_add(i64::from(payload.ttl_sec) * 1000)
            .saturating_add(STALE_SKEW_MS);
        if now_ms > ends {
            return PushAdmission::Stale;
        }
        PushAdmission::Show
    }
}
