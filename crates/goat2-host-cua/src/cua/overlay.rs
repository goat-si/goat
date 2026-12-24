//! Host-side native agent cursor overlay translator and state machine (Stage 1B).
//!
//! Lifted from GOAT v1 @ `916b5ccc1b2`:
//! - `apps/server/src/cua/ComputerUseOverlay.ts` (owner ordering, point retention across
//!   positionless phases, capture-in-flight hide suppression, pause/end hides)
//! - `apps/server/src/cua/agentCursorReports.ts` (`setEnabled` overlay-only toggle, redraw
//!   without bumping sequence)
//! - `packages/contracts/src/computerUseOverlay.ts` (`AgentCursorOwner`, nested `{fx, fy}` point,
//!   hide reasons, phases)
//!
//! Produces the JSON commands written to the macOS helper's fd 3 overlay channel
//! (`apps/desktop/native/computer-use-helper/Overlay.swift` & `OverlayOrder.swift`), honoring
//! `HostCursorConfig` (`showAgentCursor`, `cursorNameLabel`, `cursorWindowBorder`, multi-bot /
//! `waiting_for_user` badge, and agent `screen.cursor.setEnabled`).

use std::collections::{HashMap, VecDeque};

use goat2_contracts::{
    AgentCursorOwner, AgentCursorPhase, AgentCursorPoint, AgentCursorSnapshot, PreviewFrameCursor,
    PreviewFrameCursorPhase, ThreadId,
};
use serde_json::{Value, json};

use super::cursor_sync::{HostCursorConfig, HostCursorEmitter, HostCursorFrame};
use super::live_frames::LiveFrameCursorCandidate;
use crate::cursor::{CursorHideReason, CursorPhaseEvent};

mod bindings;
mod events;
#[allow(unused_imports, reason = "the parent re-exports what bindings defines")]
use bindings::*;
#[allow(unused_imports, reason = "the parent re-exports what events defines")]
use events::*;

/// Canonical per-target key used for cross-OS daemon `host_cursor_frame` / `host_cursor_forget`.
pub fn host_cursor_key(thread_id: &ThreadId, target_id: &str) -> String {
    format!("{}:{target_id}", thread_id.as_str())
}

/// Bound macOS desktop window metadata for a screen cursor target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayTargetBinding {
    pub window_id: u64,
    pub pid: u64,
    pub app: String,
    /// Bot or thread display name rendered beside the cursor when `cursorNameLabel` shows it.
    pub cursor_label: String,
}

/// Host-level safety suppression holding the native overlay hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlaySuppression {
    EmergencyStopped,
    ScreenLocked,
    HumanInputPaused,
    /// A driver shutdown did not confirm exit; the overlay stays hidden until recovery.
    StopUnconfirmed,
    /// A screenshot capture was cancelled or failed unsettled; hidden until the driver recycles.
    CaptureCancelled,
    /// Secure input (a password field) is on somewhere on the desktop.
    SecureInput,
}

impl OverlaySuppression {
    pub fn hide_reason(self) -> &'static str {
        match self {
            Self::EmergencyStopped => "ended",
            Self::ScreenLocked => "screen_locked",
            Self::HumanInputPaused => "human_input",
            Self::StopUnconfirmed => "ended",
            Self::CaptureCancelled => "capture_cancelled",
            Self::SecureInput => "secure_input",
        }
    }
}

const MAX_TRACKED_OWNERS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct OwnerKey {
    environment_id: String,
    run_id: String,
    turn_id: String,
    target_id: String,
}

impl OwnerKey {
    fn from_owner(id: &AgentCursorOwner) -> Self {
        Self {
            environment_id: id.environment_id.clone(),
            run_id: id.run_id.as_str().to_owned(),
            turn_id: id.turn_id.clone(),
            target_id: id.target_id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TurnKey {
    environment_id: String,
    run_id: String,
    turn_id: String,
}

impl TurnKey {
    fn from_owner(id: &AgentCursorOwner) -> Self {
        Self {
            environment_id: id.environment_id.clone(),
            run_id: id.run_id.as_str().to_owned(),
            turn_id: id.turn_id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AcceptedOwner {
    identity: AgentCursorOwner,
    hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TurnRecord {
    target_id: String,
    generation: u64,
    hidden: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct ActiveOverlay {
    thread_id: ThreadId,
    run_id: Option<String>,
    target_id: String,
    binding: OverlayTargetBinding,
    identity: Option<AgentCursorOwner>,
    phase: AgentCursorPhase,
    point: Option<AgentCursorPoint>,
    label: Option<String>,
    needs_you: bool,
    overlay_enabled: bool,
    tool: Option<String>,
}

/// Pure-logic state machine translating host `CursorPhaseEvent`s, window bindings, captures,
/// suppressions, and live `HostCursorConfig` updates into fd 3 overlay JSON commands.
#[derive(Debug, Default)]
pub struct NativeOverlayBridge {
    bindings: HashMap<(ThreadId, String), OverlayTargetBinding>,
    /// Active input tool name per `(thread, target)` for concise border status copy.
    active_tools: HashMap<(ThreadId, String), String>,
    target_order: VecDeque<(ThreadId, String)>,
    /// Per-owner accepted state & tombstones (bounded LRU) so concurrent runs never suppress
    /// each other and earlier tombstones are never lost when another run takes over.
    owners: HashMap<OwnerKey, AcceptedOwner>,
    owner_order: VecDeque<OwnerKey>,
    /// Per-turn active target/generation (bounded LRU) so same-turn A -> B -> A switches still
    /// drop stale generation reports from an earlier target even after the newer target ends.
    turn_active: HashMap<TurnKey, TurnRecord>,
    turn_order: VecDeque<TurnKey>,
    /// Last active desktop overlay state (for settings toggles and post-capture restore).
    active: Option<ActiveOverlay>,
    /// Number of in-flight captures requiring the overlay to remain off-screen.
    capturing: usize,
    /// Host-wide safety suppression (emergency stop, screen lock, human input pause).
    suppressed: Option<OverlaySuppression>,
    /// Whether the helper overlay panel may currently be visible on screen.
    visible_on_helper: bool,
    /// Pending cross-OS daemon cursor keys that must be released via `host_cursor_forget` after
    /// `unbind_target`, `unbind_thread`, `unbind_run`, `end_turn`, or suppression/emergency stop.
    pending_cursor_forgets: Vec<String>,
    /// The window placed beside GOAT: its border shows and stays until it is put back.
    staged_window: Option<u64>,
    /// Latest host-clock-stamped desktop cursor snapshot per `(thread_id, window_id)` for
    /// single-clock pairing inside `LiveFramesHub::deliver`.
    live_cursors: HashMap<(ThreadId, u64), LiveFrameCursorCandidate>,
}

/// Pure command builder for a `show` overlay payload. Returns `None` when both `showCursor` and
/// `showBorder` are disabled (the caller should emit `hide`).
#[allow(clippy::too_many_arguments)]
pub fn build_show_command(
    binding: &OverlayTargetBinding,
    identity: Option<&AgentCursorOwner>,
    phase: &AgentCursorPhase,
    point: Option<AgentCursorPoint>,
    snapshot_label: Option<&str>,
    tool: Option<&str>,
    config: &HostCursorConfig,
    event_overlay_enabled: bool,
    snapshot_needs_you: bool,
    overlay_only: bool,
) -> Option<Value> {
    if is_hidden_phase(phase) {
        return None;
    }
    let show_cursor =
        config.show_agent_cursor && config.agent_cursor_enabled && event_overlay_enabled;
    let show_border = config.cursor_window_border;
    if !show_cursor && !show_border {
        return None;
    }
    let needs_you = config.waiting_for_user || snapshot_needs_you;
    let show_name_label = show_cursor && (config.show_session_label() || needs_you);
    let cursor_label = snapshot_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let trimmed = binding.cursor_label.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .unwrap_or("GOAT");
    let status_text = overlay_status_text(&binding.app, tool, needs_you);

    let mut obj = serde_json::Map::new();
    obj.insert("op".into(), Value::String("show".into()));
    obj.insert("windowId".into(), json!(binding.window_id));
    obj.insert("pid".into(), json!(binding.pid));
    obj.insert("phase".into(), Value::String(phase_str(phase).into()));
    obj.insert("showCursor".into(), Value::Bool(show_cursor));
    obj.insert("showBorder".into(), Value::Bool(show_border));
    obj.insert("showNameLabel".into(), Value::Bool(show_name_label));
    obj.insert("cursorLabel".into(), Value::String(cursor_label.into()));
    obj.insert("needsYou".into(), Value::Bool(needs_you));
    obj.insert("escEnabled".into(), Value::Bool(true));
    obj.insert("statusText".into(), Value::String(status_text));
    if overlay_only {
        obj.insert("overlayOnly".into(), Value::Bool(true));
    }
    if let Some(id) = identity {
        obj.insert("identity".into(), owner_json(id));
    }
    if let Some(pt) = point
        && pt.fx.is_finite()
        && pt.fy.is_finite()
    {
        obj.insert(
            "point".into(),
            json!({
                "fx": pt.fx.clamp(0.0, 1.0),
                "fy": pt.fy.clamp(0.0, 1.0),
            }),
        );
    }
    Some(Value::Object(obj))
}

fn build_scoped_hide_command(
    identity: &AgentCursorOwner,
    phase: &AgentCursorPhase,
    reason: Option<CursorHideReason>,
    overlay_only: bool,
) -> Value {
    // v1 ComputerUseOverlay.ts:184-186: "The macOS helper ends its MCP session on a pause or end
    // reason; only the lease's own pause and end may send one. A target's cursor ending, turning
    // private or being taken over only hides." Scoped hides therefore send `reason: "idle"` (or
    // `"capture"` for screenshot hides) while preserving `phase` (`"hidden"` / `"yielded"`) and
    // `identity` so `OverlayOrder.swift` still enforces terminal generation ordering.
    let reason_str = match reason {
        Some(CursorHideReason::Capture) => "capture",
        _ => "idle",
    };
    let mut obj = serde_json::Map::new();
    obj.insert("op".into(), Value::String("hide".into()));
    obj.insert("identity".into(), owner_json(identity));
    obj.insert("phase".into(), Value::String(phase_str(phase).into()));
    obj.insert("reason".into(), Value::String(reason_str.into()));
    if overlay_only {
        obj.insert("overlayOnly".into(), Value::Bool(true));
    }
    Value::Object(obj)
}

fn owner_json(identity: &AgentCursorOwner) -> Value {
    json!({
        "environmentId": identity.environment_id,
        "runId": identity.run_id.as_str(),
        "turnId": identity.turn_id,
        "targetId": identity.target_id,
        "generation": identity.generation,
        "sequence": identity.sequence,
    })
}

fn same_owner(a: &AgentCursorOwner, b: &AgentCursorOwner) -> bool {
    a.environment_id == b.environment_id
        && a.run_id == b.run_id
        && a.turn_id == b.turn_id
        && a.target_id == b.target_id
}

fn same_authority(a: &AgentCursorOwner, b: &AgentCursorOwner) -> bool {
    same_owner(a, b)
}

fn is_hidden_phase(phase: &AgentCursorPhase) -> bool {
    matches!(phase, AgentCursorPhase::Hidden | AgentCursorPhase::Yielded)
}

fn accepts_same_owner(
    prev: &AcceptedOwner,
    incoming: &AgentCursorOwner,
    phase: &AgentCursorPhase,
    allow_same_sequence: bool,
) -> bool {
    if incoming.generation != prev.identity.generation {
        return incoming.generation > prev.identity.generation;
    }
    if prev.hidden {
        // v1 CursorStateOrdering.ts:29-33: never revive a hidden/yielded cursor in the same
        // generation, but still accept a newer-sequence terminal hide/yield.
        return is_hidden_phase(phase) && incoming.sequence > prev.identity.sequence;
    }
    if allow_same_sequence {
        incoming.sequence >= prev.identity.sequence
    } else {
        incoming.sequence > prev.identity.sequence
    }
}

pub fn phase_str(phase: &AgentCursorPhase) -> &'static str {
    match phase {
        AgentCursorPhase::Moving => "moving",
        AgentCursorPhase::Acting => "acting",
        AgentCursorPhase::Thinking => "thinking",
        AgentCursorPhase::Resting => "resting",
        AgentCursorPhase::Yielded => "yielded",
        AgentCursorPhase::Hidden => "hidden",
        AgentCursorPhase::Unknown(_) => "resting",
    }
}

pub fn hide_reason_str(reason: CursorHideReason) -> &'static str {
    match reason {
        CursorHideReason::Idle => "idle",
        CursorHideReason::Capture => "capture",
        CursorHideReason::HumanInput => "human_input",
        CursorHideReason::Takeover => "takeover",
        CursorHideReason::Private => "private",
        CursorHideReason::ScreenLocked => "screen_locked",
        CursorHideReason::Ended => "ended",
    }
}

/// Human-readable short app name for the native overlay status pill (e.g. `com.apple.calculator`
/// -> `Calculator`, `com.apple.TextEdit` -> `TextEdit`, `Notes` -> `Notes`).
pub fn overlay_app_label(app: &str) -> String {
    let trimmed = app.trim();
    if trimmed.is_empty() {
        return "App".to_owned();
    }
    let tail = if trimmed.contains('.') && !trimmed.contains(' ') {
        trimmed.rsplit('.').next().unwrap_or(trimmed)
    } else {
        trimmed
    };
    let mut chars = tail.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
        }
        Some(_) => tail.to_owned(),
        None => "App".to_owned(),
    }
}

fn overlay_action_verb(tool: Option<&str>) -> &'static str {
    match tool {
        Some("click" | "right_click" | "double_click") => "Clicking",
        Some("move_cursor") => "Moving in",
        Some("type_text" | "set_value") => "Typing in",
        Some("press_key" | "hotkey") => "Pressing key in",
        Some("scroll") => "Scrolling",
        Some("drag") => "Dragging in",
        Some("bring_to_front") => "Focusing",
        Some("invoke_menu") => "Using menu in",
        Some("select_text" | "select_option") => "Selecting in",
        Some("launch_app") => "Launching",
        _ => "Controlling",
    }
}

pub fn overlay_status_text(app: &str, tool: Option<&str>, waiting_for_user: bool) -> String {
    let label = overlay_app_label(app);
    if waiting_for_user {
        format!("Waiting for you · {label}")
    } else {
        let verb = overlay_action_verb(tool);
        format!("GOAT · {verb} {label}")
    }
}

#[cfg(test)]
#[path = "overlay_tests.rs"]
mod tests;
