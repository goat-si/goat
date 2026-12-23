//! Live desktop computer-use preview frames authority and helper bridge.
//!
//! Ported from GOAT 1 `apps/server/src/preview/DesktopFrames.ts:75-468`,
//! `apps/desktop/src/cua/frameFollower.ts:24-137`, and
//! `apps/desktop/native/computer-use-helper/Frames.swift:63-295` @ `916b5ccc1b2`.
//!
//! A window is captured ONLY while at least one viewer is subscribed and its `FrameGate` is open:
//! computer use enabled, thread active (with live CUA activity/lease matching Esc), not
//! emergency-stopped/paused/screen-locked, and the non-host window matches the thread's app
//! approval. These frames serve authenticated human viewers. Agent privacy signals do not
//! blank the owner's view. Every arriving frame is re-checked against the live gate, active
//! `framesId`, synchronous `LiveStateSignal` generation fence, size/width/JPEG bounds (`480px`,
//! `256 KiB`), and `pace()` cadence (`>= 500ms`) before fan-out through each viewer's 1-slot
//! latest-only watch channel.
//!
//! No new macOS privacy prompts are ever raised here: the helper's `frames` method uses
//! `CGPreflightScreenCaptureAccess()` only (`Frames.swift:131`).

mod driver_source;
mod fake_source;
mod helper_source;
mod hub;
#[cfg(test)]
mod idle_timer_tests;
mod jpeg_encode;
mod png_to_jpeg;
pub(crate) mod shm_ring;
#[cfg(test)]
mod tests;

pub use driver_source::DriverFrameSource;
pub use fake_source::{FakeE2eControlProvider, FakeE2eFrameSource};
pub use helper_source::{HelperFrameSource, parse_helper_frame_event};
pub(crate) use hub::CAPTURE_STOP_DEADLINE;
pub use hub::{LiveFramesHub, LiveStateSignal, PreviewFrameSubscription};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use goat2_contracts::{
    AgentCursorPhase, AgentCursorSnapshot, PreviewFrameCursor, PreviewFrameEvent, PreviewFrameMime,
    PreviewFrameNoPicture, ThreadId, limits,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::manifest::app_key;
use super::private_mode::DisplayMaskPolicy;

/// Periodic safety reconcile while viewers are watching (v1 `DesktopFrames.ts:53`).
pub(super) const RECONCILE_MS: u64 = 5_000;
/// Retry interval after a transient helper write/start failure or unexpected exit (v1 `DesktopFrames.ts:55`).
pub(super) const RETRY_MS: u64 = 1_000;
/// Maximum allowed frame height matching `goat2-contracts` schema (`preview_frames.rs:46`).
const PREVIEW_FRAME_MAX_HEIGHT: u32 = 4_096;
/// Maximum base64 character length for `PREVIEW_FRAME_MAX_BYTES` (`preview_frames.rs:50`).
const PREVIEW_FRAME_MAX_BASE64_LEN: usize = limits::PREVIEW_FRAME_MAX_BYTES.div_ceil(3) * 4;

/// Active bound desktop window known for a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTargetInfo {
    pub thread_id: ThreadId,
    pub pid: u32,
    pub window_id: u64,
    pub app_id: String,
    pub bundle_id: Option<String>,
    pub app_name: Option<String>,
    pub window_title: Option<String>,
    pub updated_at_ms: i64,
}

/// Snapshot of host/thread computer-use state used to evaluate `frame_gate`.
#[derive(Debug, Clone)]
pub struct LiveControlSnapshot {
    pub enabled: bool,
    pub frames_supported: bool,
    pub emergency_stopped: bool,
    pub session_locked: bool,
    pub paused: bool,
    /// Agent privacy state retained for snapshot consumers. Neither flag gates owner frames.
    pub secure_input_active: bool,
    pub private_mode_enabled: bool,
    /// When `Some`, strict app allowlist enforced by host and passed to helper `target.apps`.
    /// When `None`, non-strict mode (person-started FullAccess), matching v1 `DesktopFrames.ts:115`.
    pub approved_apps: Option<Vec<String>>,
    pub target: Option<LiveTargetInfo>,
    pub run_active: bool,
}

/// Whether a watched target's window may be captured right now, or why not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameGate {
    Open {
        pid: u32,
        window_id: u64,
        bundle_id: Option<String>,
        window_title: Option<String>,
        apps: Option<Vec<String>>,
    },
    Closed(PreviewFrameNoPicture),
}

/// Wire target sent to the helper's `frames` method (`Frames.swift:29-56`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureTarget {
    pub key: String,
    pub pid: u32,
    pub window_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apps: Option<Vec<String>>,
    pub max_width: u32,
    pub interval_ms: u32,
}

/// A viewer's requested capture dimensions and cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewerAsk {
    pub max_width: u32,
    pub interval_ms: u32,
}

impl ViewerAsk {
    pub fn clamped(max_width: Option<u32>, frame_interval_ms: Option<u32>) -> Self {
        Self {
            max_width: max_width.unwrap_or(limits::PREVIEW_FRAME_MAX_WIDTH).clamp(
                limits::PREVIEW_FRAME_MIN_WIDTH,
                limits::PREVIEW_FRAME_MAX_WIDTH,
            ),
            interval_ms: frame_interval_ms
                .unwrap_or(limits::PREVIEW_FRAME_MIN_INTERVAL_MS)
                .clamp(limits::PREVIEW_FRAME_MIN_INTERVAL_MS, 60_000),
        }
    }
}

/// Message emitted asynchronously by a capture source (helper or fake).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperFrameMessage {
    Frame {
        frames_id: u64,
        key: String,
        width: u32,
        height: u32,
        data: String,
        captured_at: Option<u64>,
    },
    Unavailable {
        frames_id: u64,
        key: String,
        reason: PreviewFrameNoPicture,
    },
    /// A diagnostic requires a privacy wipe but does not establish a privacy-only refusal.
    PrivateAndRevoke { frames_id: u64, key: String },
    /// Helper process exited unexpectedly (stdout EOF) while capturing `frames_id`.
    SourceExited { frames_id: u64 },
}

impl HelperFrameMessage {
    pub(super) fn frames_id(&self) -> u64 {
        match self {
            Self::Frame { frames_id, .. }
            | Self::PrivateAndRevoke { frames_id, .. }
            | Self::Unavailable { frames_id, .. }
            | Self::SourceExited { frames_id } => *frames_id,
        }
    }
}

/// Viewer subscription parameters from `ClientFrame::SubscribePreviewFrames`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewFrameWatch {
    pub thread_id: ThreadId,
    pub bundle_id: Option<String>,
    pub target: Option<String>,
    pub ask: ViewerAsk,
}

impl PreviewFrameWatch {
    pub fn key(&self) -> String {
        format!(
            "{}\0{}\0{}",
            self.thread_id.as_str(),
            self.bundle_id.as_deref().unwrap_or(""),
            self.target.as_deref().unwrap_or("")
        )
    }
}

/// The dedicated owner capture session never shares the agent driver's display mask.
/// The driver's environment contract accepts bundle and PID lists only.
static OWNER_MASK: std::sync::LazyLock<DisplayMaskPolicy> =
    std::sync::LazyLock::new(|| DisplayMaskPolicy {
        allowed_pids: Vec::new(),
        excluded_bundle_ids: super::manifest::GOAT_EXCLUDED_BUNDLE_IDS
            .iter()
            .map(|id| (*id).to_owned())
            .collect(),
        redact_rects: Vec::new(),
        private_mode_enabled: false,
    });

impl LiveTargetInfo {
    /// Reuse the manifest's protected-app opt-in, which always excludes GOAT, the driver
    /// and web-app shims. Check both names even when the bundle is the approval key.
    pub(super) fn owner_target_allowed(&self) -> bool {
        let app = super::manifest::ListedApp {
            bundle_id: self.bundle_id.clone(),
            executable: Some(self.app_id.clone()),
            ..Default::default()
        };
        self.pid != 0
            && self.pid != std::process::id()
            && !super::manifest::requestable_apps(&[app], &[], true).is_empty()
    }
}

/// Owner frames honor PID scope and app approval independently of the agent's display mask.
pub fn frame_gate(snap: &LiveControlSnapshot, mask: &DisplayMaskPolicy) -> FrameGate {
    if !snap.enabled || !snap.run_active {
        return FrameGate::Closed(PreviewFrameNoPicture::Stopped);
    }
    if snap.emergency_stopped || snap.session_locked || snap.paused {
        return FrameGate::Closed(PreviewFrameNoPicture::Paused);
    }
    if !snap.frames_supported {
        return FrameGate::Closed(PreviewFrameNoPicture::Unsupported);
    }
    let Some(target) = snap.target.as_ref() else {
        return FrameGate::Closed(PreviewFrameNoPicture::WindowUnknown);
    };
    if target.pid == 0 {
        return FrameGate::Closed(PreviewFrameNoPicture::WindowUnknown);
    }
    if !target.owner_target_allowed()
        || (!mask.allowed_pids.is_empty() && !mask.allowed_pids.contains(&target.pid))
    {
        return FrameGate::Closed(PreviewFrameNoPicture::AppNotApproved);
    }
    if let Some(apps) = snap.approved_apps.as_ref() {
        let candidate = target.bundle_id.as_deref().unwrap_or(&target.app_id);
        let key = app_key(candidate);
        if !apps.iter().any(|allowed| app_key(allowed) == key) {
            return FrameGate::Closed(PreviewFrameNoPicture::AppNotApproved);
        }
    }
    FrameGate::Open {
        pid: target.pid,
        window_id: target.window_id,
        bundle_id: target.bundle_id.clone(),
        window_title: target.window_title.clone(),
        apps: snap.approved_apps.clone(),
    }
}

/// Builds the helper wire `apps` allowlist from the gate's approved keys, preserving the target's
/// exact-cased macOS `CFBundleIdentifier` when it matches an approved key so both updated
/// case-insensitive helpers and older case-sensitive helpers admit mixed-case bundle IDs.
fn wire_approved_apps(apps: Option<&[String]>, bundle_id: Option<&str>) -> Option<Vec<String>> {
    let list = apps?;
    let mut out = Vec::with_capacity(list.len() + 1);
    let mut seen = BTreeSet::new();
    for entry in list {
        let trimmed = entry.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    if let Some(exact) = bundle_id.map(str::trim).filter(|s| !s.is_empty()) {
        let exact_key = app_key(exact);
        if list.iter().any(|allowed| app_key(allowed) == exact_key) && seen.insert(exact.to_owned())
        {
            out.push(exact.to_owned());
        }
    }
    out.sort();
    Some(out)
}

/// Coalesces viewers per capture key into deterministic capture targets (v1 `DesktopFrames.ts:134-158`).
pub fn plan_frames(
    gates: &BTreeMap<String, FrameGate>,
    asks: &BTreeMap<String, Vec<ViewerAsk>>,
) -> Vec<CaptureTarget> {
    let mut targets = Vec::new();
    for (key, viewers) in asks {
        if viewers.is_empty() {
            continue;
        }
        let Some(FrameGate::Open {
            pid,
            window_id,
            bundle_id,
            apps,
            ..
        }) = gates.get(key)
        else {
            continue;
        };
        let max_width = viewers
            .iter()
            .map(|v| v.max_width)
            .max()
            .unwrap_or(limits::PREVIEW_FRAME_MAX_WIDTH)
            .clamp(
                limits::PREVIEW_FRAME_MIN_WIDTH,
                limits::PREVIEW_FRAME_MAX_WIDTH,
            );
        let interval_ms = viewers
            .iter()
            .map(|v| v.interval_ms)
            .min()
            .unwrap_or(limits::PREVIEW_FRAME_MIN_INTERVAL_MS)
            .max(limits::PREVIEW_FRAME_MIN_INTERVAL_MS);
        targets.push(CaptureTarget {
            key: key.clone(),
            pid: *pid,
            window_id: *window_id,
            apps: wire_approved_apps(apps.as_deref(), bundle_id.as_deref()),
            max_width,
            interval_ms,
        });
    }
    targets
}

fn same_apps(a: Option<&[String]>, b: Option<&[String]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            let set_a: BTreeSet<String> = a.iter().map(|s| app_key(s)).collect();
            let set_b: BTreeSet<String> = b.iter().map(|s| app_key(s)).collect();
            set_a == set_b
        }
        _ => false,
    }
}

/// Re-checks every arriving helper frame against active `frames_id`, live `gate`, JPEG validity,
/// and width/byte caps (v1 `DesktopFrames.ts:171-213`).
pub fn admit_frame(
    msg: &HelperFrameMessage,
    active_frames_id: u64,
    targets: &[CaptureTarget],
    gate: Option<&FrameGate>,
    now_ms: u64,
) -> Option<PreviewFrameEvent> {
    let (frames_id, key) = match msg {
        HelperFrameMessage::Frame { frames_id, key, .. }
        | HelperFrameMessage::PrivateAndRevoke { frames_id, key }
        | HelperFrameMessage::Unavailable { frames_id, key, .. } => (*frames_id, key.as_str()),
        HelperFrameMessage::SourceExited { .. } => return None,
    };
    if frames_id != active_frames_id {
        return None;
    }
    let target = targets.iter().find(|candidate| candidate.key == key)?;
    let Some(FrameGate::Open {
        pid,
        window_id,
        apps,
        ..
    }) = gate
    else {
        return None;
    };
    if *pid != target.pid
        || *window_id != target.window_id
        || !same_apps(apps.as_deref(), target.apps.as_deref())
    {
        return None;
    }
    match msg {
        HelperFrameMessage::PrivateAndRevoke { .. } => Some(PreviewFrameEvent::Unavailable {
            reason: PreviewFrameNoPicture::Private,
        }),
        HelperFrameMessage::Unavailable { reason, .. } => {
            Some(PreviewFrameEvent::Unavailable { reason: *reason })
        }
        HelperFrameMessage::Frame {
            width,
            height,
            data,
            captured_at,
            ..
        } => {
            if *width == 0
                || *height == 0
                || *width > target.max_width
                || *width > limits::PREVIEW_FRAME_MAX_WIDTH
                || *height > PREVIEW_FRAME_MAX_HEIGHT
                || data.is_empty()
                || data.len() > PREVIEW_FRAME_MAX_BASE64_LEN
            {
                return Some(PreviewFrameEvent::Unavailable {
                    reason: PreviewFrameNoPicture::CaptureFailed,
                });
            }
            let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(data) else {
                return Some(PreviewFrameEvent::Unavailable {
                    reason: PreviewFrameNoPicture::CaptureFailed,
                });
            };
            // Must be <= 256 KiB and start with JPEG SOI bytes (0xFF 0xD8).
            if decoded.len() > limits::PREVIEW_FRAME_MAX_BYTES
                || decoded.len() < 2
                || decoded[0] != 0xFF
                || decoded[1] != 0xD8
            {
                return Some(PreviewFrameEvent::Unavailable {
                    reason: PreviewFrameNoPicture::CaptureFailed,
                });
            }
            // A timestamp later than now means the host clock stepped back during capture; count it
            // as unstamped (v1 `DesktopFrames.ts:200-204`).
            let stamped = captured_at.filter(|&ts| ts <= now_ms);
            let final_captured_at = stamped.unwrap_or(now_ms);
            let age_ms = stamped.map(|ts| now_ms.saturating_sub(ts));
            Some(PreviewFrameEvent::Frame {
                seq: 0,
                width: *width,
                height: *height,
                viewport_width: None,
                viewport_height: None,
                mime: PreviewFrameMime::ImageJpeg,
                data: data.clone(),
                captured_at: Some(final_captured_at),
                age_ms,
                cursor: None,
                cursor_state: None,
                window_id: (*window_id != 0).then_some(*window_id),
            })
        }
        HelperFrameMessage::SourceExited { .. } => None,
    }
}

/// Pairs an optional cursor snapshot with an admitted live preview frame when the cursor belongs
/// to the same desktop window and was observed at or before `captured_at` (`cursor_at_ms > captured_at`
/// is rejected as post-capture; `cursor_at_ms <= captured_at` reflects the cursor at capture time).
pub fn pair_frame_cursor(
    event: &mut PreviewFrameEvent,
    candidate_window_id: Option<u64>,
    cursor_at_ms: Option<u64>,
    legacy_cursor: Option<PreviewFrameCursor>,
    snapshot: Option<AgentCursorSnapshot>,
) {
    let PreviewFrameEvent::Frame {
        captured_at,
        cursor,
        cursor_state,
        window_id,
        ..
    } = event
    else {
        return;
    };
    if snapshot.as_ref().is_some_and(|state| {
        matches!(
            state.phase,
            AgentCursorPhase::Hidden | AgentCursorPhase::Yielded
        )
    }) {
        return;
    }
    if let (Some(frame_win), Some(cand_win)) = (*window_id, candidate_window_id)
        && frame_win != cand_win
    {
        return;
    }
    if let (Some(frame_at), Some(cand_at)) = (*captured_at, cursor_at_ms)
        && cand_at > frame_at
    {
        return;
    }
    if let Some(c) = legacy_cursor
        && window_id.is_none_or(|frame_win| frame_win == c.window_id)
    {
        *cursor = Some(c);
    }
    if let Some(state) = snapshot {
        *cursor_state = Some(state);
    }
}

/// Host-observed active desktop cursor snapshot available for pairing with an admitted live
/// preview frame on the host wall clock (`wall_ms()`).
#[derive(Debug, Clone, PartialEq)]
pub struct LiveFrameCursorCandidate {
    pub window_id: Option<u64>,
    /// Host wall-clock epoch ms (`wall_ms()`) when this cursor state was observed.
    pub cursor_at_ms: Option<u64>,
    pub legacy_cursor: Option<PreviewFrameCursor>,
    pub snapshot: Option<AgentCursorSnapshot>,
}

/// Paces frames so the long-run rate stays at most one per `interval_ms`, carrying up to half an
/// interval of lateness to tolerate timer jitter (v1 `DesktopFrames.ts:220-223`).
pub fn pace(now_ms: u64, next_at: Option<u64>, interval_ms: u64) -> Option<u64> {
    if next_at.is_some_and(|next| now_ms < next) {
        return None;
    }
    let floor = now_ms.saturating_sub(interval_ms / 2);
    Some(
        next_at
            .unwrap_or(now_ms)
            .max(floor)
            .saturating_add(interval_ms),
    )
}

/// Parses a helper `frameUnavailable` reason string into a typed `PreviewFrameNoPicture`.
pub fn parse_no_picture_reason(raw: &str) -> PreviewFrameNoPicture {
    match raw {
        "screenRecordingNotGranted" => PreviewFrameNoPicture::ScreenRecordingNotGranted,
        "windowUnknown" => PreviewFrameNoPicture::WindowUnknown,
        "windowGone" => PreviewFrameNoPicture::WindowGone,
        "appNotApproved" => PreviewFrameNoPicture::AppNotApproved,
        "private" => PreviewFrameNoPicture::Private,
        "paused" => PreviewFrameNoPicture::Paused,
        "stopped" => PreviewFrameNoPicture::Stopped,
        "unsupported" => PreviewFrameNoPicture::Unsupported,
        _ => PreviewFrameNoPicture::CaptureFailed,
    }
}

/// Provider of current live control snapshots and synchronous state-change signals.
#[async_trait]
pub trait LiveControlProvider: Send + Sync {
    async fn snapshot(&self, watch: &PreviewFrameWatch) -> LiveControlSnapshot;
    fn state_signal(&self) -> Arc<LiveStateSignal>;
    /// Optional logical window dimensions (`width`, `height` in window points) so clients map
    /// pointer taps accurately against downscaled preview JPEGs.
    fn target_viewport_size(&self, _watch: &PreviewFrameWatch) -> Option<(u32, u32)> {
        None
    }
    /// Optional active desktop cursor candidate for pairing with an admitted live frame on the
    /// single host wall clock via [`pair_frame_cursor`].
    fn target_cursor(&self, _watch: &PreviewFrameWatch) -> Option<LiveFrameCursorCandidate> {
        None
    }
    /// The capture path confirmed that this window of `thread` no longer exists.
    fn window_closed(&self, _thread: &ThreadId, _pid: u32, _window_id: u64) {}
}

/// Capture backend producing frames for requested window targets (real macOS helper or test fake).
#[async_trait]
pub trait FrameCaptureSource: Send + Sync {
    fn supports_frames(&self) -> bool;
    /// Cancels any in-flight helper pipe write or RPC ack wait when a newer request or stop arrives.
    fn cancel_pending(&self) {}
    async fn set_targets(
        &self,
        frames_id: u64,
        targets: Vec<CaptureTarget>,
        private_mode: bool,
        sink: mpsc::UnboundedSender<HelperFrameMessage>,
    ) -> Result<(), String>;
    async fn stop(&self);
}

pub(crate) fn wall_ms() -> u64 {
    hub::wall_ms()
}
