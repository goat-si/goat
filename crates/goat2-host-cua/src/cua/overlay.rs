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
    /// Latest host-clock-stamped desktop cursor snapshot per `(thread_id, window_id)` for
    /// single-clock pairing inside `LiveFramesHub::deliver`.
    live_cursors: HashMap<(ThreadId, u64), LiveFrameCursorCandidate>,
}

impl NativeOverlayBridge {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or refreshes the bound macOS window metadata for a desktop target.
    pub fn bind_target(
        &mut self,
        thread_id: ThreadId,
        target_id: impl Into<String>,
        binding: OverlayTargetBinding,
    ) {
        let target_id = target_id.into();
        let key = (thread_id.clone(), target_id.clone());
        self.bindings.insert(key.clone(), binding.clone());
        self.touch_target(key);
        if let Some(active) = self.active.as_mut()
            && active.thread_id == thread_id
            && active.target_id == target_id
        {
            active.binding = binding;
        }
    }

    /// Removes a desktop target binding. If that target is currently shown, returns a non-fatal
    /// `hide` (`reason: "idle"`, per v1 `ComputerUseOverlay.ts:184-186` so the shared macOS helper
    /// never interrupts its `McpNativeSession`). Also queues `host_cursor_forget` for this target.
    pub fn unbind_target(&mut self, thread_id: &ThreadId, target_id: &str) -> Option<Value> {
        let key = (thread_id.clone(), target_id.to_owned());
        let removed_window = self.bindings.remove(&key).map(|b| b.window_id);
        let had_binding = removed_window.is_some();
        self.active_tools.remove(&key);
        self.target_order.retain(|entry| entry != &key);
        if let Some(win_id) = removed_window {
            let still_bound = self
                .bindings
                .iter()
                .any(|((t, _), b)| t == thread_id && b.window_id == win_id);
            if !still_bound {
                self.live_cursors.remove(&(thread_id.clone(), win_id));
            }
        }
        let was_active = self
            .active
            .as_ref()
            .is_some_and(|a| &a.thread_id == thread_id && a.target_id == target_id);
        if had_binding || was_active {
            self.push_cursor_forget(host_cursor_key(thread_id, target_id));
        }
        if was_active {
            self.active = None;
            self.visible_on_helper = false;
            return Some(json!({"op": "hide", "reason": "idle"}));
        }
        None
    }

    /// Clears all desktop bindings for a thread (e.g., thread/foreground end). Uses `reason:
    /// "idle"` so the shared macOS helper does not terminate its `McpNativeSession` for other
    /// active threads (v1 `ComputerUseOverlay.ts:184-186`). Also queues `host_cursor_forget` for
    /// every unbound target in the thread.
    pub fn unbind_thread(&mut self, thread_id: &ThreadId) -> Option<Value> {
        let unbound_keys: Vec<String> = self
            .bindings
            .keys()
            .filter(|(t, _)| t == thread_id)
            .map(|(t, target)| host_cursor_key(t, target))
            .collect();
        self.bindings.retain(|(t, _), _| t != thread_id);
        self.active_tools.retain(|(t, _), _| t != thread_id);
        self.target_order.retain(|(t, _)| t != thread_id);
        self.live_cursors.retain(|(t, _), _| t != thread_id);
        for k in unbound_keys {
            self.push_cursor_forget(k);
        }
        if let Some(active) = self.active.as_ref().filter(|a| &a.thread_id == thread_id) {
            let active_key = host_cursor_key(&active.thread_id, &active.target_id);
            self.push_cursor_forget(active_key);
            self.active = None;
            self.visible_on_helper = false;
            return Some(json!({"op": "hide", "reason": "idle"}));
        }
        None
    }

    /// Records or clears the active input tool verb (e.g. `"click"`, `"type_text"`) for status copy.
    pub fn set_target_tool(&mut self, thread_id: &ThreadId, target_id: &str, tool: Option<&str>) {
        let key = (thread_id.clone(), target_id.to_owned());
        match tool {
            Some(name) => {
                self.active_tools.insert(key.clone(), name.to_owned());
                self.touch_target(key);
                if let Some(active) = self.active.as_mut()
                    && &active.thread_id == thread_id
                    && active.target_id == target_id
                {
                    active.tool = Some(name.to_owned());
                }
            }
            None => {
                self.active_tools.remove(&key);
                if let Some(active) = self.active.as_mut()
                    && &active.thread_id == thread_id
                    && active.target_id == target_id
                {
                    active.tool = None;
                }
            }
        }
    }

    fn touch_target(&mut self, key: (ThreadId, String)) {
        self.target_order.retain(|entry| entry != &key);
        self.target_order.push_back(key);
        while self.target_order.len() > MAX_TRACKED_OWNERS {
            let pos = self
                .target_order
                .iter()
                .position(|(thread, target)| {
                    !self.active.as_ref().is_some_and(|active| {
                        &active.thread_id == thread && &active.target_id == target
                    })
                })
                .expect("at most one target is active");
            let evicted = self.target_order.remove(pos).expect("position exists");
            self.bindings.remove(&evicted);
            self.active_tools.remove(&evicted);
        }
    }

    /// Clears any residual active overlay belonging to a finished `run_id` (including bind-only,
    /// launch-only, or post-screenshot overlays with no active phase entry). Uses `reason: "idle"`
    /// so the shared macOS helper does not terminate its `McpNativeSession`.
    pub fn unbind_run(&mut self, run_id: &str) -> Option<Value> {
        self.live_cursors.retain(|_, candidate| {
            candidate
                .snapshot
                .as_ref()
                .is_none_or(|snap| snap.identity.run_id.as_str() != run_id)
        });
        if let Some(active) = self
            .active
            .as_ref()
            .filter(|a| a.run_id.as_deref() == Some(run_id))
        {
            let key = host_cursor_key(&active.thread_id, &active.target_id);
            self.push_cursor_forget(key);
            self.active = None;
            self.visible_on_helper = false;
            return Some(json!({"op": "hide", "reason": "idle"}));
        }
        None
    }

    /// Ends a turn for `thread_id` / `turn_id`: hides any active overlay for that turn on the
    /// macOS fd-3 helper and queues `host_cursor_forget` keys for daemon-backed transports.
    pub fn end_turn(&mut self, thread_id: &ThreadId, turn_id: &str) -> Option<Value> {
        let mut turn_keys: Vec<String> = self
            .owners
            .keys()
            .filter(|k| k.turn_id == turn_id)
            .map(|k| host_cursor_key(thread_id, &k.target_id))
            .collect();
        self.owners.retain(|k, _| k.turn_id != turn_id);
        self.owner_order.retain(|k| k.turn_id != turn_id);
        self.turn_active.retain(|k, _| k.turn_id != turn_id);
        self.turn_order.retain(|k| k.turn_id != turn_id);
        self.live_cursors.retain(|(t, _), candidate| {
            t != thread_id
                || candidate
                    .snapshot
                    .as_ref()
                    .is_none_or(|snap| snap.identity.turn_id != turn_id)
        });
        let matches_active = self.active.as_ref().is_some_and(|a| {
            &a.thread_id == thread_id && a.identity.as_ref().is_none_or(|id| id.turn_id == turn_id)
        });
        if matches_active && let Some(active) = self.active.take() {
            turn_keys.push(host_cursor_key(&active.thread_id, &active.target_id));
            self.visible_on_helper = false;
            for key in turn_keys {
                self.push_cursor_forget(key);
            }
            return Some(json!({"op": "hide", "reason": "idle"}));
        }
        for key in turn_keys {
            self.push_cursor_forget(key);
        }
        None
    }

    /// Resets transient helper state after a driver restart (a fresh helper draws nothing yet).
    pub fn reset_for_new_driver(&mut self) {
        self.owners.clear();
        self.owner_order.clear();
        self.turn_active.clear();
        self.turn_order.clear();
        self.active = None;
        self.capturing = 0;
        self.visible_on_helper = false;
        self.pending_cursor_forgets.clear();
        self.live_cursors.clear();
    }

    /// Returns the latest active host-clock-stamped cursor candidate for `(thread_id, window_id)`
    /// unless a safety suppression is holding the overlay hidden.
    pub fn live_cursor_for(
        &self,
        thread_id: &ThreadId,
        window_id: u64,
    ) -> Option<LiveFrameCursorCandidate> {
        if self.suppressed.is_some() {
            return None;
        }
        self.live_cursors
            .get(&(thread_id.clone(), window_id))
            .cloned()
    }

    /// Drains cursor keys queued for `host_cursor_forget` on daemon-backed transports (Windows,
    /// Linux, and daemon-backed macOS) after unbind, turn-end, or safety suppression transitions.
    pub fn drain_pending_cursor_forgets(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_cursor_forgets)
    }

    /// Projects the currently active desktop overlay state into a monotonic cross-OS
    /// [HostCursorFrame] at global screen coordinates `(x, y)` for daemon-backed transports.
    ///
    /// Returns `None` if no target is active, if `(x, y)` is non-finite, or if capture/suppression
    /// is holding the cursor hidden (in which case a `visible: false` frame is emitted only when
    /// explicitly requested via [Self::build_hidden_host_cursor_frame]).
    pub fn build_active_host_cursor_frame(
        &self,
        emitter: &mut HostCursorEmitter,
        config: &HostCursorConfig,
        x: f64,
        y: f64,
    ) -> Option<HostCursorFrame> {
        let active = self.active.as_ref()?;
        let key = host_cursor_key(&active.thread_id, &active.target_id);
        let visible = self.capturing == 0
            && self.suppressed.is_none()
            && !is_hidden_phase(&active.phase)
            && config.show_agent_cursor
            && config.agent_cursor_enabled
            && active.overlay_enabled;
        let pressed = visible && matches!(active.phase, AgentCursorPhase::Acting);
        emitter.next_frame(&key, x, y, visible, pressed)
    }

    fn push_cursor_forget(&mut self, key: String) {
        if !key.trim().is_empty() && !self.pending_cursor_forgets.contains(&key) {
            self.pending_cursor_forgets.push(key);
        }
    }

    fn queue_all_active_forgets(&mut self) {
        let keys: Vec<String> = self
            .bindings
            .keys()
            .map(|(t, target)| host_cursor_key(t, target))
            .collect();
        for key in keys {
            self.push_cursor_forget(key);
        }
        if let Some(active) = self.active.as_ref() {
            let active_key = host_cursor_key(&active.thread_id, &active.target_id);
            self.push_cursor_forget(active_key);
        }
    }

    fn accepts_scoped(
        &self,
        identity: &AgentCursorOwner,
        phase: &AgentCursorPhase,
        allow_same_sequence: bool,
    ) -> bool {
        let owner_key = OwnerKey::from_owner(identity);
        if let Some(prev) = self.owners.get(&owner_key)
            && !accepts_same_owner(prev, identity, phase, allow_same_sequence)
        {
            return false;
        }
        let turn_key = TurnKey::from_owner(identity);
        if let Some(turn) = self.turn_active.get(&turn_key)
            && turn.target_id != identity.target_id
        {
            // Different target within the SAME turn (A -> B -> A): any strictly older generation
            // (< turn.generation) is always stale even after the newer target ends (e.g. a
            // replayed same-sequence overlayOnly event for A after B is evicted). Equal generation
            // cannot overtake a live target.
            let allowed = identity.generation > turn.generation
                || (identity.generation == turn.generation && turn.hidden);
            if !allowed {
                return false;
            }
        }
        true
    }

    fn record_scoped(&mut self, identity: &AgentCursorOwner, hidden: bool) {
        let owner_key = OwnerKey::from_owner(identity);
        self.owners.insert(
            owner_key.clone(),
            AcceptedOwner {
                identity: identity.clone(),
                hidden,
            },
        );
        if let Some(pos) = self.owner_order.iter().position(|k| k == &owner_key) {
            self.owner_order.remove(pos);
        }
        self.owner_order.push_back(owner_key);
        let active_key = self
            .active
            .as_ref()
            .and_then(|a| a.identity.as_ref())
            .map(OwnerKey::from_owner);
        while self.owner_order.len() > MAX_TRACKED_OWNERS {
            if let Some(pos) = self
                .owner_order
                .iter()
                .position(|k| active_key.as_ref() != Some(k))
            {
                if let Some(evicted) = self.owner_order.remove(pos) {
                    self.owners.remove(&evicted);
                }
            } else {
                break;
            }
        }
        let turn_key = TurnKey::from_owner(identity);
        let update_turn = self.turn_active.get(&turn_key).is_none_or(|prev| {
            prev.target_id == identity.target_id
                || identity.generation > prev.generation
                || (identity.generation == prev.generation && prev.hidden)
        });
        if update_turn {
            self.turn_active.insert(
                turn_key.clone(),
                TurnRecord {
                    target_id: identity.target_id.clone(),
                    generation: identity.generation,
                    hidden,
                },
            );
            if let Some(pos) = self.turn_order.iter().position(|k| k == &turn_key) {
                self.turn_order.remove(pos);
            }
            self.turn_order.push_back(turn_key);
            let active_turn_key = self
                .active
                .as_ref()
                .and_then(|a| a.identity.as_ref())
                .map(TurnKey::from_owner);
            while self.turn_order.len() > MAX_TRACKED_OWNERS {
                if let Some(pos) = self
                    .turn_order
                    .iter()
                    .position(|k| active_turn_key.as_ref() != Some(k))
                {
                    if let Some(evicted) = self.turn_order.remove(pos) {
                        self.turn_active.remove(&evicted);
                    }
                } else {
                    break;
                }
            }
        }
    }

    /// Translates one host `CursorPhaseEvent` into a native fd 3 command, if applicable to a
    /// bound desktop window. Browser tabs and stale owner updates return `None`.
    pub fn on_cursor_event(
        &mut self,
        event: &CursorPhaseEvent,
        config: &HostCursorConfig,
    ) -> Option<Value> {
        let target_id = &event.snapshot.identity.target_id;
        let key = (event.thread_id.clone(), target_id.clone());
        let binding = self.bindings.get(&key).cloned().or_else(|| {
            // Also allow hides for the currently active target even if it was just unbound.
            self.active
                .as_ref()
                .filter(|a| a.thread_id == event.thread_id && a.target_id == *target_id)
                .map(|a| a.binding.clone())
        })?;

        let identity = &event.snapshot.identity;
        let phase = &event.snapshot.phase;

        if !self.accepts_scoped(identity, phase, event.overlay_only) {
            return None;
        }

        if is_hidden_phase(phase) {
            if event.hide_reason == Some(CursorHideReason::Capture) {
                // Capture hides are temporary: keep `self.active` (including its last point) and
                // do not poison the owner's tombstone so `end_capture` restores cleanly. When
                // `begin_capture` is already active, the capture path has already enqueued its
                // acknowledged capture hide, so avoid sending a duplicate unacked frame.
                if self.capturing > 0 {
                    return None;
                }
                self.visible_on_helper = false;
                return Some(json!({"op": "hide", "reason": "capture"}));
            }
            let is_currently_shown = self.active.as_ref().is_none_or(|a| {
                a.thread_id == event.thread_id
                    && a.target_id == *target_id
                    && a.identity
                        .as_ref()
                        .is_none_or(|active_id| same_owner(active_id, identity))
            });
            self.record_scoped(identity, true);
            self.live_cursors
                .remove(&(event.thread_id.clone(), binding.window_id));
            if is_currently_shown {
                self.active = None;
                self.visible_on_helper = false;
                return Some(build_scoped_hide_command(
                    identity,
                    phase,
                    event.hide_reason,
                    event.overlay_only,
                ));
            }
            // Another concurrent live run owns the visible panel: record this owner's tombstone
            // without hiding the active run's overlay.
            return None;
        }

        // Preserve the last point of the same authority across positionless phases (v1 R12).
        let carried_point = event.snapshot.point.or_else(|| {
            self.active
                .as_ref()
                .filter(|prev| {
                    prev.identity
                        .as_ref()
                        .is_some_and(|prev_id| same_authority(prev_id, identity))
                })
                .and_then(|prev| prev.point)
        });

        let tool = match phase {
            AgentCursorPhase::Acting | AgentCursorPhase::Moving => {
                self.active_tools.get(&key).cloned()
            }
            _ => None,
        };

        // When another run toggles `screen.cursor.setEnabled(false|true)` (`overlay_only: true`),
        // update the currently visible owner's shared `overlay_enabled` flag without switching the
        // displayed window/owner away from the active run, so hiding/restoring targets the panel
        // actually on screen (v1 agentCursorReports.ts:174-175,209-214).
        let is_other_run_overlay_toggle = event.overlay_only
            && self.active.as_ref().is_some_and(|a| {
                a.identity
                    .as_ref()
                    .is_some_and(|active_id| !same_owner(active_id, identity))
            });
        self.record_scoped(identity, false);
        if !event.overlay_only {
            let observed_at_ms = super::live_frames::wall_ms();
            let snapshot = AgentCursorSnapshot {
                identity: identity.clone(),
                phase: phase.clone(),
                point: carried_point,
                label: event.snapshot.label.clone(),
                needs_you: event.snapshot.needs_you,
            };
            let legacy_cursor = carried_point.map(|point| PreviewFrameCursor {
                window_id: binding.window_id,
                point,
                phase: match phase {
                    AgentCursorPhase::Resting => PreviewFrameCursorPhase::Resting,
                    _ => PreviewFrameCursorPhase::Acting,
                },
            });
            self.live_cursors.insert(
                (event.thread_id.clone(), binding.window_id),
                LiveFrameCursorCandidate {
                    window_id: Some(binding.window_id),
                    cursor_at_ms: Some(observed_at_ms),
                    legacy_cursor,
                    snapshot: Some(snapshot),
                },
            );
        }
        if is_other_run_overlay_toggle {
            if let Some(active) = self.active.as_mut() {
                active.overlay_enabled = event.overlay_enabled;
            }
        } else {
            self.active = Some(ActiveOverlay {
                thread_id: event.thread_id.clone(),
                run_id: Some(identity.run_id.as_str().to_owned()),
                target_id: target_id.clone(),
                binding,
                identity: Some(identity.clone()),
                phase: phase.clone(),
                point: carried_point,
                label: event.snapshot.label.clone(),
                needs_you: event.snapshot.needs_you == Some(true),
                overlay_enabled: event.overlay_enabled,
                tool,
            });
        }

        if self.capturing > 0 || self.suppressed.is_some() {
            return None;
        }

        self.render_active(config, event.overlay_only)
    }

    /// Re-evaluates the currently active overlay after a live change to `showAgentCursor`,
    /// `cursorNameLabel`, `cursorWindowBorder`, `agent_cursor_enabled`, `active_bots`, or
    /// `waiting_for_user`.
    pub fn on_settings_changed(&mut self, config: &HostCursorConfig) -> Option<Value> {
        if self.capturing > 0 || self.suppressed.is_some() {
            return None;
        }
        if let Some(active) = self.active.as_mut() {
            // Live settings updates sync the effective agent-cursor toggle too.
            active.overlay_enabled = config.agent_cursor_enabled;
        }
        self.render_active(config, true)
    }

    /// Enters a screenshot capture window: returns `(hide_cmd, was_visible)` where `hide_cmd` is
    /// `{"op": "hide", "reason": "capture"}` to enqueue and await on fd 3, and `was_visible`
    /// records whether the helper panel may have been on screen before the hide. Suppresses any
    /// concurrent `show` until `end_capture`.
    pub fn begin_capture(&mut self) -> (Value, bool) {
        let was_visible = self.visible_on_helper;
        self.capturing += 1;
        self.visible_on_helper = false;
        (json!({"op": "hide", "reason": "capture"}), was_visible)
    }

    /// Returns whether a screenshot capture hide window is currently active.
    pub fn is_capturing(&self) -> bool {
        self.capturing > 0
    }

    /// Returns the last known cursor point for `(thread_id, target_id)` if currently active.
    pub fn active_point_for(
        &self,
        thread_id: &ThreadId,
        target_id: &str,
    ) -> Option<AgentCursorPoint> {
        self.active
            .as_ref()
            .filter(|a| &a.thread_id == thread_id && a.target_id == target_id)
            .and_then(|a| a.point)
    }

    /// Leaves a screenshot capture window without redrawing (used when a capture hide failed
    /// confirmation, the driver dropped, the target was evicted, or the capture future was
    /// cancelled). When `hide_unconfirmed` is true, marks `visible_on_helper = true` so subsequent
    /// captures still know the panel may be visible on screen.
    pub fn cancel_capture(&mut self, hide_unconfirmed: bool) {
        self.capturing = self.capturing.saturating_sub(1);
        if hide_unconfirmed {
            self.visible_on_helper = true;
        }
    }

    /// Exits a screenshot capture window. When no capture remains in flight and the overlay is not
    /// suppressed, returns the restored `show` command (with `overlayOnly: true`) if visible.
    pub fn end_capture(&mut self, config: &HostCursorConfig) -> Option<Value> {
        self.capturing = self.capturing.saturating_sub(1);
        if self.capturing > 0 || self.suppressed.is_some() {
            return None;
        }
        self.render_active(config, true)
    }

    /// Clears active visual state when the engine enters a host-level suppression (emergency
    /// stop, screen lock, human-input pause) without leaving a sticky suppression flag inside
    /// the bridge (the engine gates `show` dynamically against its live atomic/pause flags).
    pub fn clear_active_for_suppression(&mut self) {
        self.queue_all_active_forgets();
        self.active = None;
        self.turn_active.clear();
        self.turn_order.clear();
        self.visible_on_helper = false;
    }

    /// Updates host-level suppression (emergency stop, screen lock, human input pause).
    /// Entering suppression clears active visibility, queues `host_cursor_forget` for tracked
    /// targets, and emits a safety `hide`.
    pub fn set_suppressed(&mut self, suppression: Option<OverlaySuppression>) -> Option<Value> {
        self.suppressed = suppression;
        if let Some(sup) = suppression {
            self.queue_all_active_forgets();
            self.active = None;
            self.turn_active.clear();
            self.turn_order.clear();
            self.visible_on_helper = false;
            return Some(json!({"op": "hide", "reason": sup.hide_reason()}));
        }
        None
    }

    /// Builds a direct (unscoped) `show` command for fallback paths where `ScreenCursorPhases` is
    /// not attached (e.g. standalone unit tests or initial `bind_app` border before the first
    /// tracked call), while still honoring `showAgentCursor`, `cursorNameLabel`, and
    /// `cursorWindowBorder`.
    ///
    /// Never overwrites or emits an unscoped `show` while a scoped owner is live, keeping Rust and
    /// Swift `OverlayOrder` ownership invariants identical (v1 `CursorStateOrdering.ts:60-70`).
    #[allow(clippy::too_many_arguments)]
    pub fn show_direct(
        &mut self,
        thread_id: Option<&ThreadId>,
        run_id: Option<&str>,
        binding: OverlayTargetBinding,
        phase: AgentCursorPhase,
        point: Option<AgentCursorPoint>,
        tool: Option<&str>,
        config: &HostCursorConfig,
    ) -> Option<Value> {
        if self.capturing > 0 || self.suppressed.is_some() || self.has_scoped_active() {
            return None;
        }
        // Record direct target state BEFORE checking whether visuals are currently enabled so
        // toggling `showAgentCursor` or `cursorWindowBorder` ON later redraws immediately without
        // waiting for another app call (v1 agentCursorReports.ts:172-180,209-215).
        self.active = Some(ActiveOverlay {
            thread_id: thread_id.cloned().unwrap_or_else(|| ThreadId::new("")),
            run_id: run_id.map(str::to_owned),
            target_id: format!("window:{}", binding.window_id),
            binding: binding.clone(),
            identity: None,
            phase: phase.clone(),
            point,
            label: None,
            needs_you: false,
            overlay_enabled: config.agent_cursor_enabled,
            tool: tool.map(str::to_owned),
        });
        let show_cursor = config.effective_enabled();
        let show_border = config.cursor_window_border;
        if !show_cursor && !show_border {
            self.visible_on_helper = false;
            return None;
        }
        let cmd = build_show_command(
            &binding,
            None,
            &phase,
            point,
            None,
            tool,
            config,
            config.agent_cursor_enabled,
            false,
            false,
        )?;
        self.visible_on_helper = true;
        Some(cmd)
    }

    /// Returns whether the bridge currently tracks an active scoped owner.
    pub fn has_scoped_active(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.identity.is_some())
    }

    fn render_active(&mut self, config: &HostCursorConfig, overlay_only: bool) -> Option<Value> {
        let active = self.active.as_ref()?;
        let cmd = build_show_command(
            &active.binding,
            active.identity.as_ref(),
            &active.phase,
            active.point,
            active.label.as_deref(),
            active.tool.as_deref(),
            config,
            active.overlay_enabled,
            active.needs_you,
            overlay_only,
        );
        match cmd {
            Some(show) => {
                self.visible_on_helper = true;
                Some(show)
            }
            None => {
                let was_visible = self.visible_on_helper;
                self.visible_on_helper = false;
                if was_visible || overlay_only {
                    // Emit an unscoped `overlayOnly` idle hide (v1 agentCursorReports.ts:174-175,
                    // 209-214) so disabling the shared overlay always hides whichever run's panel
                    // is currently visible on the helper without poisoning any owner tombstone.
                    Some(json!({
                        "op": "hide",
                        "reason": "idle",
                        "overlayOnly": true,
                    }))
                } else {
                    None
                }
            }
        }
    }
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
        Some("select_text") => "Selecting in",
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
