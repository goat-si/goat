//! Exclusive takeover for paired UI, phone and authorized peer `/mesh/panel_stream` via
//! `LiveFramesHub`. MCP, `screen_run` and agent tools cannot enter this path.
//!
//! Recheck enablement, emergency stop, lock, pause, Plan and app admission on every takeover and
//! input. Exclude GOAT, driver and denied or revoked apps. Secure input and private titles do not
//! block the owner. Send only to the bound `(pid, window_id)` in `window_points`. The shared
//! driver can refuse. Agents on the thread or app process receive `user_in_control`.
//!
//! Local input synchronously revokes all leases and emits `LiveViewControlChanged`. Disconnect,
//! phone revocation, unsubscribe, stop, lock, app revocation and driver loss also revoke
//! synchronously. Lock `CuaAppEngine::inner` before `DesktopLiveControlState::leases`, then bump
//! the atomic signal. Never await or invoke `on_revoked` while holding `leases`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{
    LiveViewControlState, LiveViewController, LiveViewInputAck, LiveViewInputEvent,
    LiveViewKeyAction, LiveViewMouseAction, LiveViewMouseButton, PreviewFrameSurface, ThreadId,
};
use goat2_host_screen::screen::live_control::{
    ControlAlive, ControlRevokedCallback, LiveViewControlError, is_forbidden_live_key,
};
use serde_json::{Map, Value, json};

use super::desktop::frames::Rect;
use super::live_frames::LiveStateSignal;
use super::manifest::app_key;

mod plan;
#[allow(unused_imports, reason = "the parent re-exports what plan defines")]
pub use plan::*;

#[cfg(test)]
mod tests;

/// Drag distance threshold in logical window points matching GOAT 1 `TAP_SLOP_PX = 8`.
const DRAG_THRESHOLD_PTS: f64 = 8.0;

/// Verified admitted desktop app window bound to a thread.
#[derive(Debug, Clone, PartialEq)]
pub struct AdmittedDesktopTarget {
    pub pid: u32,
    pub window_id: u64,
    /// Lowercased normalized app key for policy / approval / revocation comparisons.
    pub app_key: String,
    /// Original-case bundle/app identifier matching `CuaAppEngine`'s `inner.admitted` set so
    /// mixed-case macOS bundle IDs (e.g. `com.apple.TextEdit`) do not trigger a driver restart.
    pub driver_app_id: String,
    pub window_bounds: Option<Rect>,
}

impl AdmittedDesktopTarget {
    pub fn viewport_dimensions(&self) -> (Option<u32>, Option<u32>) {
        let Some(bounds) = self
            .window_bounds
            .filter(|b| b.w.is_finite() && b.h.is_finite() && b.w > 0.0 && b.h > 0.0)
        else {
            return (None, None);
        };
        let w = bounds.w.round().clamp(1.0, 16_384.0) as u32;
        let h = bounds.h.round().clamp(1.0, 16_384.0) as u32;
        (Some(w), Some(h))
    }
}

/// What is known about the keyboard focus inside the controlled window.
#[derive(Clone, Copy, Default)]
pub(super) struct TypingFocus {
    /// A control inside it had the focus since the person's last click, or since they took control.
    pub(super) seen: bool,
    pub(super) clicked: Option<tokio::time::Instant>,
    /// When an input of the person last gave the front back, which takes the focus away. A click
    /// ends it, unless nothing in the window has the focus after it: a toolbar button takes none.
    pub(super) front_turn: Option<tokio::time::Instant>,
}

struct DesktopLease {
    conn_id: u64,
    /// Taken by the person at this host (local UI): their own keyboard and mouse never revoke it.
    local: bool,
    alive: ControlAlive,
    target: AdmittedDesktopTarget,
    on_revoked: ControlRevokedCallback,
    pending_press: Option<PendingMousePress>,
    /// False once the person let go, while their last inputs may still wait in the queue.
    may_take_front: bool,
    typing_focus: TypingFocus,
}

/// Shared synchronous lease table owned by `CuaAppEngine` and referenced by `DesktopLiveControl`
/// (acyclic: `CuaAppEngine` holds `Arc<DesktopLiveControlState>`, never `Arc<DesktopLiveControl>`).
pub struct DesktopLiveControlState {
    signal: Arc<LiveStateSignal>,
    generation: AtomicU64,
    leases: Mutex<HashMap<ThreadId, DesktopLease>>,
    /// The last window whose focus went with a foreground turn. Who takes control of it again types
    /// into the same window without a focus.
    front_turn: Mutex<Option<(u64, tokio::time::Instant)>>,
}

impl DesktopLiveControlState {
    pub fn new(signal: Arc<LiveStateSignal>) -> Arc<Self> {
        Arc::new(Self {
            signal,
            generation: AtomicU64::new(1),
            leases: Mutex::new(HashMap::new()),
            front_turn: Mutex::new(None),
        })
    }

    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel)
    }

    fn revoked_state(thread_id: &ThreadId, generation: u64) -> LiveViewControlState {
        LiveViewControlState {
            thread_id: thread_id.clone(),
            surface: PreviewFrameSurface::Desktop,
            tab_id: None,
            controller: LiveViewController::None,
            can_operate: true,
            generation,
            viewport_width: None,
            viewport_height: None,
        }
    }

    fn notify_revoked(callbacks: Vec<(ControlRevokedCallback, LiveViewControlState)>) {
        for (cb, state) in callbacks {
            cb(state);
        }
    }

    pub fn has_any_lease(&self) -> bool {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases.values().any(|l| l.alive.is_alive())
    }

    pub fn has_thread_lease(&self, thread_id: &ThreadId) -> bool {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases
            .get(thread_id)
            .is_some_and(|lease| lease.alive.is_alive())
    }

    /// True if `thread_id`, `pid`, or normalized `target_app_key` is currently controlled by a
    /// paired human viewer (Privacy Rule 3).
    pub fn is_thread_pid_or_app_controlled(
        &self,
        thread_id: &ThreadId,
        pid: Option<u32>,
        target_app_key: Option<&str>,
    ) -> bool {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        if leases
            .get(thread_id)
            .is_some_and(|lease| lease.alive.is_alive())
        {
            return true;
        }
        let norm_app = target_app_key.map(app_key);
        leases.values().any(|lease| {
            lease.alive.is_alive()
                && (pid.is_some_and(|p| lease.target.pid == p)
                    || norm_app
                        .as_deref()
                        .is_some_and(|needle| lease.target.app_key == needle))
        })
    }

    /// True if `thread_id` OR any thread holding a desktop live-control lease on `pid` is
    /// currently controlled by a paired human viewer (Privacy Rule 3).
    pub fn is_thread_or_pid_controlled(&self, thread_id: &ThreadId, pid: Option<u32>) -> bool {
        self.is_thread_pid_or_app_controlled(thread_id, pid, None)
    }

    /// Verifies that `(conn_id, thread_id)` still holds a live lease for `(pid, window_id)`.
    pub fn holds_lease(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
        pid: u32,
        window_id: u64,
    ) -> bool {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases.get(thread_id).is_some_and(|lease| {
            lease.conn_id == conn_id
                && lease.alive.is_alive()
                && lease.target.pid == pid
                && lease.target.window_id == window_id
        })
    }

    /// The person let go: what they typed before still arrives, but nothing takes the front any more.
    pub fn end_front(&self, conn_id: u64, thread_id: &ThreadId) {
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(lease) = leases.get_mut(thread_id).filter(|l| l.conn_id == conn_id) {
            lease.may_take_front = false;
        }
    }

    pub(super) fn may_take_front(&self, conn_id: u64, thread_id: &ThreadId) -> bool {
        let leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        leases
            .get(thread_id)
            .is_some_and(|l| l.conn_id == conn_id && l.may_take_front)
    }

    /// The state after "change". The default when the person lost control meanwhile.
    pub(super) fn typing_focus(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
        change: impl FnOnce(&mut TypingFocus),
    ) -> TypingFocus {
        let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
        let lease = leases.get_mut(thread_id).filter(|l| l.conn_id == conn_id);
        lease.map_or_else(TypingFocus::default, |lease| {
            change(&mut lease.typing_focus);
            let window = lease.target.window_id;
            let mut last = self.front_turn.lock().unwrap_or_else(|e| e.into_inner());
            match lease.typing_focus.front_turn {
                Some(at) => *last = Some((window, at)),
                None => *last = last.filter(|(of, _)| *of != window),
            }
            lease.typing_focus
        })
    }

    /// Synchronously releases a single thread's lease held by `conn_id` (no revocation callback
    /// fired to the releasing caller).
    pub fn release_thread_for_connection(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> LiveViewControlState {
        let mut released = false;
        let generation = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            if leases
                .get(thread_id)
                .is_some_and(|lease| lease.conn_id == conn_id)
            {
                leases.remove(thread_id);
                released = true;
                self.next_generation()
            } else {
                self.generation.load(Ordering::Acquire)
            }
        };
        if released {
            self.signal.bump();
        }
        Self::revoked_state(thread_id, generation)
    }

    /// Synchronously drops every lease held by `conn_id` (disconnect / phone revocation / peer drop).
    pub fn release_all_for_connection(&self, conn_id: u64) {
        let removed = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let before = leases.len();
            leases.retain(|_, lease| lease.conn_id != conn_id);
            leases.len() != before
        };
        if removed {
            self.signal.bump();
        }
    }

    /// Externally revokes EVERY active desktop lease (local human pause, Esc stop, screen lock,
    /// driver drop, computer-use disabled) and pushes `LiveViewControlChanged` outside the lock.
    pub fn revoke_all(&self) {
        let callbacks = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            if leases.is_empty() {
                return;
            }
            leases
                .drain()
                .map(|(tid, lease)| {
                    let generation = self.next_generation();
                    (lease.on_revoked, Self::revoked_state(&tid, generation))
                })
                .collect::<Vec<_>>()
        };
        self.signal.bump();
        Self::notify_revoked(callbacks);
    }

    /// A person used this machine's keyboard or mouse: every remote viewer's lease ends (the local
    /// human always wins), while a hold the person at this host took stays.
    pub fn revoke_remote(&self) {
        let callbacks = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let remote: Vec<ThreadId> = leases
                .iter()
                .filter(|(_, lease)| !lease.local)
                .map(|(tid, _)| tid.clone())
                .collect();
            if remote.is_empty() {
                return;
            }
            remote
                .into_iter()
                .filter_map(|tid| {
                    let lease = leases.remove(&tid)?;
                    let generation = self.next_generation();
                    Some((lease.on_revoked, Self::revoked_state(&tid, generation)))
                })
                .collect::<Vec<_>>()
        };
        self.signal.bump();
        Self::notify_revoked(callbacks);
    }

    /// Externally revokes one thread's active desktop lease and pushes `LiveViewControlChanged`.
    pub fn revoke_thread(&self, thread_id: &ThreadId) {
        let callback = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            leases.remove(thread_id).map(|lease| {
                let generation = self.next_generation();
                (lease.on_revoked, Self::revoked_state(thread_id, generation))
            })
        };
        if let Some((cb, state)) = callback {
            self.signal.bump();
            cb(state);
        }
    }

    /// Externally revokes active desktop leases targeting `app` (optional `thread_id` scope) on app
    /// permission revocation / denial.
    pub fn revoke_app(&self, thread_id: Option<&ThreadId>, app: &str) {
        let needle = app_key(app);
        let callbacks = {
            let mut leases = self.leases.lock().unwrap_or_else(|e| e.into_inner());
            let matching: Vec<ThreadId> = leases
                .iter()
                .filter(|(tid, lease)| {
                    thread_id.is_none_or(|want| *tid == want) && lease.target.app_key == needle
                })
                .map(|(tid, _)| tid.clone())
                .collect();
            let mut out = Vec::with_capacity(matching.len());
            for tid in matching {
                if let Some(lease) = leases.remove(&tid) {
                    let generation = self.next_generation();
                    out.push((lease.on_revoked, Self::revoked_state(&tid, generation)));
                }
            }
            out
        };
        if !callbacks.is_empty() {
            self.signal.bump();
            Self::notify_revoked(callbacks);
        }
    }
}

/// Host engine bridge for desktop live-view takeover & input (implemented by `CuaAppEngine` and
/// mocked in unit tests).
#[async_trait]
pub trait DesktopLiveControlProvider: Send + Sync {
    /// Resolves and strictly validates the thread's bound admitted desktop app window (Rules 1 & 2).
    async fn resolve_admitted_target(
        &self,
        thread_id: &ThreadId,
    ) -> Result<AdmittedDesktopTarget, LiveViewControlError>;

    /// Synchronous gate re-check run immediately before committing a takeover lease so any
    /// concurrent stop/pause/lock/revocation/target-change fails closed (TOCTOU fence).
    fn verify_sync_gates(
        &self,
        thread_id: &ThreadId,
        target: &AdmittedDesktopTarget,
    ) -> Result<(), LiveViewControlError>;

    /// Ensures the local human input monitor is armed while a remote/phone takeover lease is held.
    async fn ensure_input_monitor_armed(&self);

    /// Dispatches one window-scoped `cua-driver` tool call under `CallSpan` after re-verifying
    /// lease ownership and Rules 1 & 2 under the engine lock.
    async fn dispatch_live_input(
        &self,
        thread_id: &ThreadId,
        target: &AdmittedDesktopTarget,
        conn_id: u64,
        tool: &'static str,
        args: Value,
    ) -> Result<(), LiveViewControlError>;

    /// Checks whether `(x, y)` in logical window points hits an editable AX field
    /// from the window's latest observation.
    async fn probe_editable(
        &self,
        thread_id: &ThreadId,
        target: &AdmittedDesktopTarget,
        x: f64,
        y: f64,
    ) -> bool;
}

/// Paired-person exclusive controller for desktop computer-use live view attached to `LiveFramesHub`.
pub struct DesktopLiveControl {
    state: Arc<DesktopLiveControlState>,
    provider: Arc<dyn DesktopLiveControlProvider>,
}

impl DesktopLiveControl {
    pub fn new(
        state: Arc<DesktopLiveControlState>,
        provider: Arc<dyn DesktopLiveControlProvider>,
    ) -> Self {
        Self { state, provider }
    }

    pub fn state(&self) -> &Arc<DesktopLiveControlState> {
        &self.state
    }

    pub async fn take_control(
        &self,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        on_revoked: ControlRevokedCallback,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        self.take_control_as(conn_id, alive, thread_id, on_revoked, false)
            .await
    }

    /// Explicit Take over by the person at this host (SOFT_PAUSE): the agent's input to the app is
    /// refused until the person hands it back, and the person's own local input keeps the hold.
    pub async fn take_control_local(
        &self,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        on_revoked: ControlRevokedCallback,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        self.take_control_as(conn_id, alive, thread_id, on_revoked, true)
            .await
    }

    async fn take_control_as(
        &self,
        conn_id: u64,
        alive: ControlAlive,
        thread_id: &ThreadId,
        on_revoked: ControlRevokedCallback,
        local: bool,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        if !alive.is_alive() {
            return Err(LiveViewControlError::new(
                "not_available",
                "Live view connection is no longer active.",
            ));
        }
        let gen_before = self.state.signal.generation();
        let target = self.provider.resolve_admitted_target(thread_id).await?;
        // Arm the local human input monitor BEFORE committing the lease so local desktop input
        // can never slip past an unstarted monitor, and zero `.await` runs after commit.
        self.provider.ensure_input_monitor_armed().await;
        let (viewport_width, viewport_height) = target.viewport_dimensions();

        let generation = {
            let mut leases = self.state.leases.lock().unwrap_or_else(|e| e.into_inner());
            // Drop any dead leases first so disconnected viewers never block takeover.
            leases.retain(|_, lease| lease.alive.is_alive());
            if !alive.is_alive() {
                return Err(LiveViewControlError::new(
                    "not_available",
                    "Live view connection is no longer active.",
                ));
            }
            // Fail closed if any host/CUA gate changed while `take_control` was awaiting
            // (`stop`, `pause`, `lock`, revocation, or turn end).
            self.provider.verify_sync_gates(thread_id, &target)?;
            if self.state.signal.generation() != gen_before {
                return Err(LiveViewControlError::new(
                    "not_available",
                    "Desktop app state changed during takeover; try again.",
                ));
            }
            if let Some(existing) = leases.get(thread_id)
                && existing.conn_id != conn_id
            {
                return Err(LiveViewControlError::new(
                    "already_controlled",
                    "Another viewer is currently controlling this app.",
                ));
            }
            if leases
                .iter()
                .any(|(tid, lease)| tid != thread_id && lease.target.pid == target.pid)
            {
                return Err(LiveViewControlError::new(
                    "already_controlled",
                    "Another viewer is currently controlling this app.",
                ));
            }
            let generation = self.state.next_generation();
            let last = *self
                .state
                .front_turn
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let front_turn = last
                .filter(|(of, _)| *of == target.window_id)
                .map(|(_, at)| at);
            leases.insert(
                thread_id.clone(),
                DesktopLease {
                    conn_id,
                    local,
                    alive,
                    target,
                    on_revoked,
                    pending_press: None,
                    may_take_front: true,
                    typing_focus: TypingFocus {
                        front_turn,
                        ..TypingFocus::default()
                    },
                },
            );
            generation
        };
        self.state.signal.bump();

        Ok(LiveViewControlState {
            thread_id: thread_id.clone(),
            surface: PreviewFrameSurface::Desktop,
            tab_id: None,
            controller: LiveViewController::You,
            can_operate: true,
            generation,
            viewport_width,
            viewport_height,
        })
    }

    pub async fn release_control(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> Result<LiveViewControlState, LiveViewControlError> {
        Ok(self.state.release_thread_for_connection(conn_id, thread_id))
    }

    pub fn release_thread_for_connection(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
    ) -> LiveViewControlState {
        self.state.release_thread_for_connection(conn_id, thread_id)
    }

    pub fn release_all_for_connection(&self, conn_id: u64) {
        self.state.release_all_for_connection(conn_id);
    }

    pub async fn send_input(
        &self,
        conn_id: u64,
        thread_id: &ThreadId,
        event: LiveViewInputEvent,
    ) -> Result<LiveViewInputAck, LiveViewControlError> {
        if matches!(
            event,
            LiveViewInputEvent::History { .. } | LiveViewInputEvent::Reload { .. }
        ) {
            return Err(LiveViewControlError::new(
                "not_supported",
                "Browser navigation actions are not supported on desktop app live view.",
            ));
        }
        if let LiveViewInputEvent::Key {
            ref key,
            ref code,
            key_code,
            modifiers,
            ..
        } = event
            && is_forbidden_desktop_live_key(key, code, key_code, modifiers)
        {
            return Err(LiveViewControlError::new(
                "forbidden_shortcut",
                "That shortcut is blocked in desktop live view.",
            ));
        }

        // Snapshot bound lease identity before async admission re-check (never hold `leases` across `.await`).
        let bound_target = {
            let leases = self.state.leases.lock().unwrap_or_else(|e| e.into_inner());
            let Some(lease) = leases.get(thread_id) else {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            };
            if lease.conn_id != conn_id || !lease.alive.is_alive() {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            }
            lease.target.clone()
        };

        // Re-validate Rules 1 & 2 before dispatching ANY input; revoke immediately if invalidated.
        let live_target = match self.provider.resolve_admitted_target(thread_id).await {
            Ok(target)
                if target.pid == bound_target.pid
                    && target.window_id == bound_target.window_id
                    && target.app_key == bound_target.app_key =>
            {
                target
            }
            Ok(_) => {
                self.state.revoke_thread(thread_id);
                return Err(LiveViewControlError::new(
                    "not_available",
                    "The admitted window changed; take control again to continue.",
                ));
            }
            Err(err) => {
                self.state.revoke_thread(thread_id);
                return Err(err);
            }
        };

        if let LiveViewInputEvent::Probe { x, y } = event {
            let editable = self
                .provider
                .probe_editable(thread_id, &live_target, f64::from(x), f64::from(y))
                .await;
            return Ok(LiveViewInputAck {
                editable: Some(editable),
            });
        }

        // Translate input & update pending mouse press under `leases.lock()`.
        let planned = {
            let mut leases = self.state.leases.lock().unwrap_or_else(|e| e.into_inner());
            let Some(lease) = leases.get_mut(thread_id) else {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            };
            if lease.conn_id != conn_id || !lease.alive.is_alive() {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            }
            // The viewer counts points in the size it got with control, whatever the window is now.
            lease.target.window_bounds = lease.target.window_bounds.or(live_target.window_bounds);
            plan_desktop_live_input(&lease.target, &event, &mut lease.pending_press)?
        };

        let Some(call) = planned else {
            return Ok(LiveViewInputAck { editable: None });
        };

        self.provider
            .dispatch_live_input(thread_id, &live_target, conn_id, call.tool, call.args)
            .await?;
        Ok(LiveViewInputAck { editable: None })
    }
}
