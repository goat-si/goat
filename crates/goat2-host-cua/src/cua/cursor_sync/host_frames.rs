//! Monotonic host-driven cursor frames for daemon-backed driver transports: the per-key
//! `(epoch, generation)` emitter and the transport that streams frames and forget notices.

use std::collections::{HashMap, VecDeque};

use async_trait::async_trait;
pub use goat2_contracts::{HostCursorCue, HostCursorTargetBounds, HostCursorTone};
use serde::{Deserialize, Serialize};

use super::super::driver::CuaDriver;

/// Maximum number of distinct host-driven cursor keys tracked in one [HostCursorEmitter].
const MAX_HOST_CURSOR_KEYS: usize = 64;

/// One monotonic host-driven cursor frame streamed over `host_cursor_frame` on daemon-backed
/// transports (Windows, Linux, and unpackaged macOS embedded daemons), plus optional cross-OS
/// display metadata (`label`, `cue`, `target_bounds`, `tone`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostCursorFrame {
    /// Bumped whenever the host reconnects or restarts the driver stream.
    pub epoch: u64,
    /// Strictly increasing per-key frame generation within an epoch.
    pub generation: u64,
    /// Stable cursor instance key (for example `<thread_id>:<target_id>`).
    pub key: String,
    /// Global screen X coordinate (must be finite).
    pub x: f64,
    /// Global screen Y coordinate (must be finite).
    pub y: f64,
    /// Whether the cursor overlay should be shown.
    pub visible: bool,
    /// Whether the primary button/action state is pressed.
    pub pressed: bool,
    /// Optional short label rendered beside the cursor (for example the agent or bot name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Optional semantic action cue (`idle`, `look`, `click`, `type`, `scroll`, `drag`, `wait`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue: Option<HostCursorCue>,
    /// Optional logical screen bounds of the active target control or window.
    #[serde(
        default,
        alias = "targetBounds",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_bounds: Option<HostCursorTargetBounds>,
    /// Optional visual emphasis tone (`accent`, `needs_you`, `muted`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<HostCursorTone>,
}

impl HostCursorFrame {
    /// True when the key is non-empty, both coordinates are finite numbers, and any optional
    /// target bounds are valid.
    pub fn is_valid(&self) -> bool {
        !self.key.trim().is_empty()
            && self.x.is_finite()
            && self.y.is_finite()
            && self
                .target_bounds
                .as_ref()
                .is_none_or(HostCursorTargetBounds::is_valid)
    }

    /// Attaches optional cross-OS display metadata (`label`, `cue`, `target_bounds`, `tone`),
    /// dropping blank labels and invalid bounds so frames remain valid.
    pub fn with_metadata(
        mut self,
        label: Option<String>,
        cue: Option<HostCursorCue>,
        target_bounds: Option<HostCursorTargetBounds>,
        tone: Option<HostCursorTone>,
    ) -> Self {
        self.label = label.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        self.cue = cue;
        self.target_bounds = target_bounds.filter(HostCursorTargetBounds::is_valid);
        self.tone = tone;
        self
    }

    /// Projects the 7 core monotonic fields accepted by `cua-driver`'s strict
    /// `host_cursor_frame` daemon schema (which uses `#[serde(deny_unknown_fields)]`).
    pub fn to_daemon_wire_value(&self) -> serde_json::Value {
        serde_json::json!({
            "epoch": self.epoch,
            "generation": self.generation,
            "key": self.key,
            "x": self.x,
            "y": self.y,
            "visible": self.visible,
            "pressed": self.pressed,
        })
    }

    /// Converts this host cursor frame into the shared [goat2_contracts::HostCursorFrame] wire
    /// contract carrying all optional cross-OS metadata fields.
    pub fn to_contract(&self) -> goat2_contracts::HostCursorFrame {
        goat2_contracts::HostCursorFrame {
            epoch: self.epoch,
            generation: self.generation,
            key: self.key.clone(),
            x: self.x,
            y: self.y,
            visible: self.visible,
            pressed: self.pressed,
            label: self.label.clone(),
            cue: self.cue.clone(),
            target_bounds: self.target_bounds,
            tone: self.tone.clone(),
        }
    }
}

/// Outcome reported by the driver's monotonic cursor bridge for one [HostCursorFrame].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameOutcome {
    /// The frame was accepted and applied to the native cursor overlay.
    Applied,
    /// A newer `(epoch, generation)` was already applied for this cursor key.
    Stale,
    /// The transport or overlay could not deliver the frame; acked generation must not advance.
    NotDelivered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyCursorState {
    next_generation: u64,
    acked: Option<(u64, u64)>,
}

/// Per-key monotonic `(epoch, generation)` emitter for cross-OS daemon cursor frames.
///
/// Reconnecting to a new driver bumps `epoch` so the fresh daemon always admits subsequent frames
/// even if a key's generation restarts at 1. Non-finite coordinates and empty keys are rejected
/// before emission. `FrameOutcome::NotDelivered` never advances the acknowledged generation.
#[derive(Debug, Clone)]
pub struct HostCursorEmitter {
    epoch: u64,
    keys: HashMap<String, KeyCursorState>,
    order: VecDeque<String>,
}

impl Default for HostCursorEmitter {
    fn default() -> Self {
        Self::new()
    }
}

impl HostCursorEmitter {
    pub fn new() -> Self {
        Self {
            epoch: 1,
            keys: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Current stream epoch (starts at 1, incremented on every reconnect).
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Bumps `epoch` after a driver restart/reconnect and resets per-key generation/ack state.
    pub fn on_reconnect(&mut self) -> u64 {
        self.epoch = self.epoch.saturating_add(1).max(1);
        self.keys.clear();
        self.order.clear();
        self.epoch
    }

    /// Builds the next monotonic [HostCursorFrame] for `key`, rejecting empty keys or non-finite
    /// coordinates. Does not advance the acknowledged generation until [Self::record_outcome]
    /// observes [FrameOutcome::Applied].
    pub fn next_frame(
        &mut self,
        key: &str,
        x: f64,
        y: f64,
        visible: bool,
        pressed: bool,
    ) -> Option<HostCursorFrame> {
        let key = key.trim();
        if key.is_empty() || !x.is_finite() || !y.is_finite() {
            return None;
        }
        let key_owned = key.to_owned();
        self.touch_key(&key_owned);
        let state = self
            .keys
            .entry(key_owned.clone())
            .or_insert(KeyCursorState {
                next_generation: 1,
                acked: None,
            });
        let generation = state.next_generation;
        state.next_generation = state.next_generation.saturating_add(1);
        Some(HostCursorFrame {
            epoch: self.epoch,
            generation,
            key: key_owned,
            x,
            y,
            visible,
            pressed,
            label: None,
            cue: None,
            target_bounds: None,
            tone: None,
        })
    }

    /// Records the driver's [FrameOutcome] for a previously built frame.
    ///
    /// Advances the acknowledged `(epoch, generation)` ONLY on [FrameOutcome::Applied].
    /// [FrameOutcome::NotDelivered] leaves the acknowledged generation untouched so the caller can
    /// re-emit or retry without skipping state.
    pub fn record_outcome(&mut self, frame: &HostCursorFrame, outcome: FrameOutcome) {
        if outcome != FrameOutcome::Applied {
            return;
        }
        let Some(state) = self.keys.get_mut(&frame.key) else {
            return;
        };
        let candidate = (frame.epoch, frame.generation);
        if state.acked.is_none_or(|prev| candidate > prev) {
            state.acked = Some(candidate);
        }
    }

    /// Returns the highest acknowledged `(epoch, generation)` for `key`, if any.
    pub fn acked_generation(&self, key: &str) -> Option<(u64, u64)> {
        self.keys.get(key.trim()).and_then(|state| state.acked)
    }

    /// Removes local monotonic tracking for `key` (paired with `host_cursor_forget`).
    pub fn forget(&mut self, key: &str) -> bool {
        let key = key.trim();
        self.order.retain(|existing| existing != key);
        self.keys.remove(key).is_some()
    }

    /// Clears all tracked cursor keys and returns them in insertion/LRU order so the caller can
    /// send `host_cursor_forget` for each one.
    pub fn forget_all(&mut self) -> Vec<String> {
        let keys: Vec<String> = self.order.drain(..).collect();
        self.keys.clear();
        keys
    }

    /// Currently tracked cursor keys.
    pub fn tracked_keys(&self) -> Vec<String> {
        self.order.iter().cloned().collect()
    }

    fn touch_key(&mut self, key: &str) {
        self.order.retain(|existing| existing != key);
        self.order.push_back(key.to_owned());
        while self.order.len() > MAX_HOST_CURSOR_KEYS {
            if let Some(evicted) = self.order.pop_front() {
                self.keys.remove(&evicted);
            }
        }
    }
}

/// Minimal async transport for streaming host cursor frames and forget notices to a driver
/// (implemented by [CuaDriver] and mocked in unit tests).
#[async_trait]
pub trait HostCursorTransport: Send + Sync {
    async fn send_cursor_frame(&self, frame: &HostCursorFrame) -> FrameOutcome;
    async fn send_cursor_forget(&self, key: &str) -> bool;
}

#[async_trait]
impl HostCursorTransport for CuaDriver {
    async fn send_cursor_frame(&self, frame: &HostCursorFrame) -> FrameOutcome {
        self.send_host_cursor_frame(frame).await
    }

    async fn send_cursor_forget(&self, key: &str) -> bool {
        self.send_host_cursor_forget(key).await
    }
}

/// Builds and emits one monotonic [HostCursorFrame] over `transport`, updating `emitter`'s acked
/// generation only when the driver reports [FrameOutcome::Applied].
pub async fn emit_host_cursor_frame(
    transport: &dyn HostCursorTransport,
    emitter: &mut HostCursorEmitter,
    key: &str,
    x: f64,
    y: f64,
    visible: bool,
    pressed: bool,
) -> Option<(HostCursorFrame, FrameOutcome)> {
    let frame = emitter.next_frame(key, x, y, visible, pressed)?;
    let outcome = transport.send_cursor_frame(&frame).await;
    emitter.record_outcome(&frame, outcome);
    Some((frame, outcome))
}

/// Clears `key` from `emitter` and sends `host_cursor_forget` over `transport`.
pub async fn forget_host_cursor(
    transport: &dyn HostCursorTransport,
    emitter: &mut HostCursorEmitter,
    key: &str,
) -> bool {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return false;
    }
    emitter.forget(trimmed);
    transport.send_cursor_forget(trimmed).await
}

/// Forgets every cursor key currently tracked by `emitter` on `transport`.
pub async fn forget_all_host_cursors(
    transport: &dyn HostCursorTransport,
    emitter: &mut HostCursorEmitter,
) -> usize {
    let keys = emitter.forget_all();
    let mut delivered = 0usize;
    for key in keys {
        if transport.send_cursor_forget(&key).await {
            delivered += 1;
        }
    }
    delivered
}
