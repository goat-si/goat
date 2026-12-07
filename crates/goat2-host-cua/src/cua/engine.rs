//! The desktop app engine behind screen.app (the AppEngine port, screen/app_port.rs) over
//! goat-cu's cua-driver (cua-driver-rs-v0.73.1-goat.1): one driver per host, started with a
//! capability manifest that admits exactly the apps a person allowed, the approval / pause /
//! lease gates before any app call, and the desktop automation engine (cua::desktop) for each
//! method.
//!
//! What this module covers, and what is refused (typed, NotSent):
//! - list_apps, list_windows (with other threads' use marked), bind_app (window matching),
//!   get_window_state / get_accessibility_tree (desktop observe), and the inputs click,
//!   right_click, scroll, drag, type_text, press_key, set_value, bring_to_front and invoke_menu
//!   (prepareDesktopInput / validateMenuInput, withoutWindowWatch and applyDesktopPointerArgs,
//!   then the driver's own outcome).
//! - launch_app (bind: true answers the opened window's binding).
//! - verify_state is the same read as get_window_state; select_text goes through the input gates
//!   to the driver's select_text.
//! - Refused: hover (tabs only; pinned driver has no desktop hover) and list_menu_bar_extras
//!   (excluded by the capability manifest).
//! - screenshot: an AppImage beside the value, never while secure input is on (checked by the
//!   host every 5 ms through the capture).
//! - Approvals: an app with no answer gets one person-only needs-you approval (cua::desk;
//!   Approve = Allow once, Always allow this session = Always allow, Decline = Deny) through
//!   [ApprovalDesk] and the call is refused app_needs_approval, nothing sent; the next call reads
//!   the answer.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use goat2_contracts::{AgentCursorPhase, AgentCursorPoint, RunId, ThreadId};
use serde_json::{Map, Value, json};

use crate::cursor::{
    CallKey, CursorHideReason, CursorPhaseEvent, ScreenCursorPhases, ScreenTargetKind,
    ScreenTargetRef,
};

use super::approvals::{AppAnswer, AppApprovals, AppVerdict};
use super::cursor_sync::{
    HostCursorConfig, HostCursorEmitter, capture_with_hidden_cursor_for, emit_host_cursor_frame,
    forget_all_host_cursors, forget_host_cursor, host_cursor_session_for_generation,
    is_session_dead_envelope, start_driver_cursor_session_for, sync_driver_cursor_for,
    with_cursor_session_for,
};
use super::desktop::bound::{
    BoundWindow, apply_input_forwarding, driver_versions_for_input, normalize_input_forwarding,
};
use super::desktop::driver_replies::{
    DispatchCategory, driver_error, driver_refusal_code, driver_refusal_metadata, driver_result,
    driver_retry_after_ms, driver_structured_payload, driver_value,
};
use super::desktop::evidence::{
    EvidenceDriver, finish_cell_tracker, seed_batch_baseline, without_unproven_close,
};
use super::desktop::guards::{GuardInput, preflight_desktop_batch};
use super::desktop::host::{ListKey, needs_app_listing, with_holders};
use super::desktop::input_plan::{
    apply_foreground_delivery, inspect_batch_member, pointer_state_for, prepare_desktop_input,
    requests_foreground_delivery, validate_menu_input, without_window_watch,
};
use super::desktop::observations::ScreenObservations;
use super::desktop::observe::{ObserveCall, ObserveDeps, ObserveDriver, run_observe};
use super::desktop::settle::{SettleProbe, WindowSettleOptions, wait_for_window_settle};
use super::desktop::stale_targets::StaleTargets;
use super::desktop::target_points::apply_desktop_pointer_args;
use super::desktop::tree_effect::{TreeBaseline, confirm_by_tree};
use super::desktop::tree_state::parse_desktop_tree_state;
use super::desktop::window_closure::{WindowClosure, window_closure};
use super::desktop::window_intent::hit_close_button;
use super::desktop::windows::{
    CellWindowTracker, CellWindowsOutcome, WindowEntry, diff_input_windows, listing_proves_absent,
    match_bind_window, parse_window_list,
};
use super::driver::{
    CuaDriver, DriverCallbacks, DriverKillHandle, DriverLaunch, DriverStartupPhase,
    DriverTransport, EnvelopeReply, OverlayHideOutcome, PendingOverlayWait, StartupPhaseTracker,
    is_driver_call_timed_out, is_driver_connection_lost,
};
use super::driver_outcome::driver_outcome_safety;
use super::leases::{
    APP_LEASE_IDLE_MS, AppLeases, AppNeed, EMERGENCY_STOP_ESC_REASON, EmergencyStopState, Refusal,
    ScreenPause, admit, need_for,
};
use super::manifest::{AdmittedApp, admitted_app_from_id, app_key, capability_manifest};
use super::overlay::{
    NativeOverlayBridge, OverlaySuppression, OverlayTargetBinding, build_show_command,
    host_cursor_key, overlay_app_label,
};
use super::private_mode::{
    CapturePrivacyVerdict, DEFAULT_REDACT_MARGIN_PX, DisplayMaskPolicy, RedactCoordSpace,
    RedactRect, evaluate_capture_privacy, extract_existing_redact_rects,
    extract_secure_redact_rects, has_focused_secure_element, is_private_mode_enabled_from_env,
    is_secure_role_or_subrole, redact_image_bytes, scrub_secure_elements_in_tree,
};
use super::refusal_routing::{
    RecoveryAction, RefusalTier, SafeRefusalCode, classify_refusal_tier, pass_through_guidance,
    project_safe_next_call,
};
use super::screen_error::{ScreenRunError, fail};
use crate::screen::app_port::{
    AppAvailabilityDiagnostic, AppAvailabilityReason, AppCallCtx, AppEngine, AppError, AppImage,
    AppMethod, AppReadiness, AppReply, CuaActivityState, Effect, TurnEndReason,
};

/// Maximum wall-clock RPC budget for a single input driver call before returning a bounded
/// `unknown_outcome` + `timeout_suspect` recycle (default 12s, C1).
const DEFAULT_PER_INPUT_RPC_TIMEOUT: Duration = Duration::from_secs(12);

/// Where a person answers an app approval: the host's needs-you requests.
#[async_trait]
pub trait ApprovalDesk: Send + Sync {
    /// Append a privacy-limited attempt or terminal record. Desks without an audit keep the
    /// default no-op; the attached host desk fails closed when its audit cannot be opened.
    fn audit(&self, _record: &super::audit_log::Record) -> std::io::Result<()> {
        Ok(())
    }

    /// Latest typed computer-use audit failure code, if the audit log is degraded or unavailable.
    fn audit_error_code(&self) -> Option<super::audit_log::AuditErrorCode> {
        None
    }

    /// Whether `thread` is currently running in read-only Plan mode (CUA is hard-refused).
    async fn plan_mode(&self, _thread: &ThreadId) -> bool {
        false
    }
    /// Whether `thread` is currently running in `RuntimeMode::FullAccess`.
    /// Owner policy: in `FullAccess`, Computer Use auto-admits all non-excluded apps and actions
    /// with zero human approval prompts, keeping only excluded-app protection, secure-input /
    /// password field protection, and human emergency stop.
    async fn full_access(&self, _thread: &ThreadId) -> bool {
        false
    }
    /// Open the Allow once / Always allow / Deny request for `app` in `thread`'s `run`, once
    /// (a second call for the same thread, run and app finds the first).
    async fn ask(&self, thread: &ThreadId, run: &RunId, app: &str) -> Result<(), ()>;
    /// The person's answer to that request, once they gave one.
    async fn answer(&self, thread: &ThreadId, run: &RunId, app: &str) -> Option<AppAnswer>;
    /// Whether whole-desktop foreground control was explicitly approved for `thread`'s `run`.
    async fn foreground_allowed(&self, _thread: &ThreadId, _run: &RunId) -> bool {
        false
    }
    /// Whether the person chose Always allow for `app` in an earlier run of `thread` (GOAT 2's
    /// Always allow lasts across runs and host restarts: docs/parity/computer-use-approvals.md).
    async fn always_allowed(&self, _thread: &ThreadId, _app: &str) -> bool {
        false
    }
    /// Whether a person started `thread`'s `run` (cua::desk::person_started_in): only such runs
    /// inherit Always allow (owner 2026-12-01). Default: not, so nothing is inherited.
    async fn person_started(&self, _thread: &ThreadId, _run: &RunId) -> bool {
        false
    }
    /// The (thread, app) Always allows a person revoked since the last call; the engine drops
    /// them (and this run's Allow once of them) before its next approval check.
    fn take_revocations(&self) -> Vec<(ThreadId, String)> {
        Vec::new()
    }
    /// True when the desk overflowed its per-app revocation queue and the engine must drop all
    /// cached Always allow / Allow once entries and leases fail-closed (re-reading the durable
    /// log on the next call).
    fn take_revoke_all(&self) -> bool {
        false
    }
    /// Non-destructive check for pending revocations so live preview frames fail closed immediately
    /// without draining the queue needed by `CuaAppEngine::drain_revocations`.
    fn is_revoked_pending(&self, _thread: &ThreadId, _app: &str) -> bool {
        false
    }
    /// Registers a synchronous signal bumped whenever an app approval is revoked or thread mode changes.
    fn set_live_frames_signal(&self, _signal: Arc<super::live_frames::LiveStateSignal>) {}
    /// Open the person-only "Paused, you used the screen" request for the pause that began at
    /// `paused_at` (wall ms) in `thread`'s `run`, once.
    async fn ask_resume(
        &self,
        _thread: &ThreadId,
        _run: &RunId,
        _paused_at: i64,
    ) -> Result<(), ()> {
        Err(())
    }
    /// Whether a person resumed that pause from the request.
    async fn resumed(&self, _thread: &ThreadId, _run: &RunId, _paused_at: i64) -> bool {
        false
    }
    /// Whether `thread` has an active run (its computer use holds leases only while it runs).
    async fn run_active(&self, _thread: &ThreadId) -> bool {
        true
    }
    /// G36: open the person-only "allow computer use" request (cua::desk::permission_request_id)
    /// naming the app the grants belong to and the missing ones, once per thread and run.
    async fn ask_permissions(
        &self,
        _thread: &ThreadId,
        _run: &RunId,
        _grantee: &str,
        _missing: &[&'static str],
    ) -> Result<(), ()> {
        Err(())
    }
    /// Whether a person declined that request.
    async fn permissions_declined(&self, _thread: &ThreadId, _run: &RunId) -> bool {
        false
    }
    /// The grants arrived: close that request if it is still open.
    async fn close_permissions(&self, _thread: &ThreadId, _run: &RunId) {}
    /// Append a concise resolved history entry on a thread halted by host-wide emergency stop.
    async fn record_emergency_stop(&self, _thread: &ThreadId, _reason: &str) {}
    /// Concise display name for the thread/bot shown beside the native agent cursor when
    /// `cursorNameLabel` is active.
    fn thread_label(&self, _thread: &ThreadId) -> Option<String> {
        None
    }
}

/// The desktop permission guide shown beside System Settings, reached through the attached
/// desktop relay (ShowPermissionGuide / ClosePermissionGuide). server.rs implements it over
/// the relay.
#[async_trait]
pub trait PermissionGuide: Send + Sync {
    /// Show the guide for `permission` ("accessibility" | "screen_recording") with `app` (the
    /// helper bundle, a real path) as the app to drag in. Returns the shown guide's id, or None
    /// when no desktop showed it (refused, none attached). The engine bounds the call by
    /// `deadline` itself.
    async fn show(
        &self,
        thread: &ThreadId,
        permission: &'static str,
        app: &std::path::Path,
        name: &'static str,
        deadline: tokio::time::Instant,
    ) -> Option<String>;
    /// Close the guide `show` returned `id` for (one waiting call never closes another's).
    async fn close(&self, id: &str);
}

/// Closes a shown guide however the wait ends, also when the call's future is dropped (Stop,
/// the cell's deadline: H3b review P2-2): the close then runs on its own task.
struct ShownGuide {
    guide: Arc<dyn PermissionGuide>,
    id: Option<String>,
}

impl ShownGuide {
    /// Keep `id` as the shown guide; the previous one is closed on its own task, so a drop
    /// in the middle can never leave it open (H3b light check P3-1).
    fn replace(&mut self, id: Option<String>) {
        let old = std::mem::replace(&mut self.id, id);
        drop(ShownGuide {
            guide: self.guide.clone(),
            id: old,
        });
    }
}

impl Drop for ShownGuide {
    fn drop(&mut self) {
        if let Some(id) = self.id.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let guide = self.guide.clone();
            runtime.spawn(async move { guide.close(&id).await });
        }
    }
}

/// How long a readiness answer is reused (the probe starts a driver).
const READY_FOR: Duration = Duration::from_secs(10);
/// Consecutive crashes or startup failures with zero answered calls before opening the crash-loop
/// circuit breaker.
const CRASH_LOOP_THRESHOLD: u32 = 3;
/// Default cooldown duration while the crash-loop circuit breaker is open.
const CRASH_LOOP_COOLDOWN: Duration = Duration::from_secs(15);
/// Maximum driver respawns permitted within [RESPAWN_CAP_WINDOW] before tripping the breaker.
const RESPAWN_CAP_MAX: usize = 6;
/// Sliding window for the bounded respawn cap.
const RESPAWN_CAP_WINDOW: Duration = Duration::from_secs(60);
/// Deterministic cleanup timeout for `turn_ended` daemon RPCs before escalating to process kill.
const TURN_ENDED_TIMEOUT: Duration = Duration::from_millis(1500);
/// Environment variable opt-out for direct driver transport (`mcp_stdio` | `embedded_daemon`).
const TRANSPORT_ENV: &str = "GOAT2_CUA_TRANSPORT";
/// Whether a person's ordinary keyboard or pointer use pauses computer use. GOAT 1 judges such
/// input but never pauses admitted background work on it (v1 apps/server/src/cua/
/// ComputerUseLeases.ts humanInput @ aff016ec4486: answers agents/refused only; its pauses are
/// takeover and screen lock), and the owner chose that for GOAT 2 on 2026-12-03: moving the mouse
/// elsewhere must not stop a background Calculator. Off, no input monitor runs and the helper never
/// gets a hide with reason human_input, which interrupts its in-flight native work
/// (McpNativeSession.swift interruptNativeMcp) and left calls waiting for their deadline. Stop, Esc,
/// screen lock and secure input still stop computer use; a pause that does hold still refuses
/// every app call at once (see [CuaAppEngine::hold_while_paused]).
const ORDINARY_INPUT_PAUSES: bool = false;

/// Outcome returned when host-wide emergency stop halts active computer-use sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmergencyStopReport {
    pub stopped_at: i64,
    pub reason: String,
    pub halted_threads: Vec<ThreadId>,
}

/// Outcome of attempting to recover a live driver whose host session ended (`DF-704`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionRecoveryOutcome {
    /// Envelope did not report a dead session (or reported a protocol error like
    /// `session_required` / `transport_lease_required` excluded from session-dead recovery).
    NotSessionDead,
    /// `start_session` succeeded on the existing transport and cursor state was re-synced.
    RevivedOnExistingTransport,
    /// Revival failed AND no other thread had an in-flight call, so the cached driver was dropped.
    RecycledDriver,
    /// Revival failed while another thread had an in-flight call (drain guard); driver recycle
    /// was deferred until drained.
    DeferredRecycleInFlight,
}

/// Live observer invoked whenever host-wide emergency stop state transitions.
pub type ControlStateObserver = Arc<dyn Fn(goat2_contracts::ComputerUseControlState) + Send + Sync>;

struct Inner {
    driver: Option<CuaDriver>,
    generation: u64,
    /// Bundle ids the running driver's manifest admits.
    admitted: BTreeSet<String>,
    /// Last `(driver_generation, cursor_config)` pushed to the running driver.
    cursor_synced: Option<(u64, HostCursorConfig)>,
    /// Open `(thread, app_key)` approval waits used to drive the cursor name badge.
    pending_approvals: HashSet<(ThreadId, String)>,
    /// True after a driver shutdown failed to confirm exit; fences follow-up actions, driver
    /// restart, and cursor sync until positive termination proof + recovery confirmation.
    unconfirmed_stop_fence: bool,
    /// True after any driver call timed out: never replay mutations, and recycle the driver
    /// connection on the next call (bumping `generation` and retiring stale reads/snapshots).
    timeout_suspect: bool,
    /// `DF-704` Step 2 drain guard: true when in-place `start_session` revival failed while
    /// another thread had an in-flight call on the cached driver, deferring recycle until drained.
    session_recycle_pending: bool,
    /// Number of settled driver calls answered by the current driver generation.
    answered_calls_in_generation: u64,
    /// Consecutive driver drops or startup failures with zero answered calls.
    zero_rt_consecutive_crashes: u32,
    /// When set and in the future, driver respawns fail closed until cooldown elapses.
    crash_loop_cooldown_until: Option<tokio::time::Instant>,
    /// Recent driver respawn timestamps enforcing the bounded respawn cap.
    respawn_timestamps: VecDeque<tokio::time::Instant>,
    /// Monotonic highest ended `turn_rank` per `session_key` so stale turn-end notices are ignored.
    last_ended_turn_rank: HashMap<String, u64>,
    /// Kill handles of driver processes whose shutdown did not confirm exit yet; recovery cannot
    /// lift `unconfirmed_stop_fence` or clear `capture_cancel_dirty` while any handle is alive.
    unconfirmed_stops: Vec<DriverKillHandle>,
    approvals: AppApprovals,
    /// Whether a person started each run seen (asked once per run; fails closed).
    person_runs: HashMap<(ThreadId, RunId), bool>,
    leases: AppLeases,
    /// The human-input monitor, started with the first admitted input.
    monitor: Option<super::human_input::InputMonitor>,
    /// The Resume requests opened for the current pause (its start, and each thread's run):
    /// a person's Resume on any of them lifts the pause for every conversation.
    resume_cards: Vec<(i64, ThreadId, RunId)>,
    /// bind_app's answers: (thread, pid, window) -> (app id, bundle id).
    bindings: HashMap<(ThreadId, u64, u64), (String, Option<String>)>,
    /// Bound windows by (thread, targetRef id).
    bound: HashMap<(ThreadId, String), BoundWindow>,
    /// Runs that explicitly called `end_foreground` to relinquish foreground delivery.
    foreground_ended: HashSet<(ThreadId, RunId)>,
    /// Duration (ms) spent in cold driver resolve/startup during the current call, if any.
    last_driver_resolve_ms: Option<u64>,
    /// Per-thread stale/dropped target reasons for actionable rebind guidance (`DF-205`).
    stale_targets: HashMap<ThreadId, StaleTargets>,
    /// Per-(thread, cell_id) window trackers across reads, batches, and verified inputs (`DF-205`).
    cell_trackers: HashMap<(ThreadId, String), CellWindowTracker>,
    /// Recent pid window lists captured on `bind_app` (`(thread, pid) -> (cell_id, windows)`).
    bound_windows_cache: HashMap<(ThreadId, u64), (String, Vec<WindowEntry>)>,
    /// Deduplicated `list_apps` cache `(driver_generation, fetched_at, app_rows)` (`DF-603`).
    last_apps_list: Option<(u64, std::time::Instant, Vec<Value>)>,
    /// Batch call keys `(thread, cell_id, call_id)` whose browser surface was already verified as
    /// native across all members during `preflight_batch` (`DF-410`).
    preflighted_browser_groups: HashSet<(ThreadId, String, u64)>,
    observations: HashMap<ThreadId, ScreenObservations>,
    epoch: u64,
}

impl Inner {
    /// Prunes unconfirmed stop handles whose process has positively exited.
    /// Returns `true` when at least one unconfirmed driver process is still alive.
    fn retain_alive_unconfirmed_stops(&mut self) -> bool {
        self.unconfirmed_stops.retain(|handle| handle.is_alive());
        !self.unconfirmed_stops.is_empty()
    }

    fn drop_bound_target(
        &mut self,
        thread: &ThreadId,
        target_id: &str,
        reason: &str,
    ) -> Option<BoundWindow> {
        let removed = self.bound.remove(&(thread.clone(), target_id.to_owned()));
        if let Some(bound) = removed.as_ref() {
            self.stale_targets
                .entry(thread.clone())
                .or_default()
                .record_dropped(target_id, bound.bundle_id.clone(), bound.window_id, reason);
        }
        self.observations
            .entry(thread.clone())
            .or_default()
            .evict_target(target_id);
        removed
    }

    fn drop_thread_targets(&mut self, thread: &ThreadId, reason: &str) {
        let ids: Vec<String> = self
            .bound
            .keys()
            .filter(|(t, _)| t == thread)
            .map(|(_, id)| id.clone())
            .collect();
        for id in ids {
            self.drop_bound_target(thread, &id, reason);
        }
        self.cell_trackers.retain(|(t, _), _| t != thread);
        self.bound_windows_cache.retain(|(t, _), _| t != thread);
    }

    fn drop_revoked_app_targets(&mut self, thread: &ThreadId, revoked_key: &str, reason: &str) {
        let ids: Vec<String> = self
            .bound
            .iter()
            .filter(|((t, _), b)| {
                t == thread && app_key(b.bundle_id.as_deref().unwrap_or(&b.app_id)) == revoked_key
            })
            .map(|((_, id), _)| id.clone())
            .collect();
        for id in ids {
            self.drop_bound_target(thread, &id, reason);
        }
    }

    fn cell_tracker_mut(&mut self, thread: &ThreadId, cell_id: &str) -> &mut CellWindowTracker {
        if self.cell_trackers.len() >= 256
            && !self
                .cell_trackers
                .contains_key(&(thread.clone(), cell_id.to_owned()))
        {
            self.cell_trackers.clear();
        }
        self.cell_trackers
            .entry((thread.clone(), cell_id.to_owned()))
            .or_default()
    }
}

fn pause_all_cursors_with(
    phases_lock: &std::sync::RwLock<Option<ScreenCursorPhases>>,
    active_lock: &std::sync::Mutex<HashMap<(ThreadId, String), ScreenTargetRef>>,
    reason: CursorHideReason,
) {
    let targets: Vec<ScreenTargetRef> = active_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain()
        .map(|(_, target)| target)
        .collect();
    if targets.is_empty() {
        return;
    }
    if let Some(phases) = phases_lock
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        for target in &targets {
            phases.paused(target, reason);
        }
    }
}

fn hide_active_overlay_with_reason(
    active_kill: &std::sync::Mutex<Option<DriverKillHandle>>,
    reason: &str,
) {
    if let Some(kill) = active_kill
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        kill.send_overlay_hide_with_reason(reason);
    }
}

#[derive(Clone)]
struct ActivityHandle {
    in_flight_calls: Arc<std::sync::atomic::AtomicUsize>,
    in_flight_threads: Arc<std::sync::Mutex<HashMap<ThreadId, usize>>>,
    session_expiries: Arc<std::sync::Mutex<HashMap<ThreadId, tokio::time::Instant>>>,
    lease_expiries: Arc<std::sync::Mutex<HashMap<ThreadId, (tokio::time::Instant, i64)>>>,
    active_until: Arc<std::sync::atomic::AtomicI64>,
    pause: Arc<std::sync::Mutex<ScreenPause>>,
    session_locked: Arc<std::sync::atomic::AtomicBool>,
    escape_tap_available: Arc<std::sync::atomic::AtomicBool>,
    desk: Arc<dyn ApprovalDesk>,
    activity_tx: tokio::sync::watch::Sender<CuaActivityState>,
    expiry_task: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    live_frames_signal: Arc<super::live_frames::LiveStateSignal>,
}

impl ActivityHandle {
    fn idle_window() -> Duration {
        Duration::from_millis(APP_LEASE_IDLE_MS.max(0) as u64)
    }

    /// Prunes expired per-thread sessions and leases using Tokio's monotonic clock, syncs the
    /// legacy `active_until` wall-ms high-water mark, and returns `(has_session, has_lease, earliest_expiry)`.
    fn prune_and_max_expiry(
        &self,
        now: tokio::time::Instant,
    ) -> (bool, bool, Option<tokio::time::Instant>) {
        let (has_session, min_session) = {
            let mut map = self
                .session_expiries
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.retain(|_, exp| *exp > now);
            (!map.is_empty(), map.values().copied().min())
        };
        let (has_lease, min_lease, max_wall_ms) = {
            let mut map = self
                .lease_expiries
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.retain(|_, (exp, _)| *exp > now);
            let min_inst = map.values().map(|(exp, _)| *exp).min();
            let max_wall = map.values().map(|(_, wall)| *wall).max().unwrap_or(0);
            (!map.is_empty(), min_inst, max_wall)
        };
        self.active_until
            .store(max_wall_ms, std::sync::atomic::Ordering::Release);
        let next_expiry = match (min_session, min_lease) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        (has_session, has_lease, next_expiry)
    }

    fn has_live_session_or_lease(&self) -> (bool, bool) {
        let (has_session, has_lease, _) = self.prune_and_max_expiry(tokio::time::Instant::now());
        (has_session, has_lease)
    }

    /// True iff `thread` currently has CUA activity (an in-flight call, live session, or live
    /// lease) matching the exact condition that arms physical Esc emergency stop.
    fn is_thread_active(&self, thread: &ThreadId) -> bool {
        let in_flight = self
            .in_flight_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .copied()
            .unwrap_or(0)
            > 0;
        if in_flight {
            return true;
        }
        let now = tokio::time::Instant::now();
        let has_session = self
            .session_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .is_some_and(|exp| *exp > now);
        if has_session {
            return true;
        }
        self.lease_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread)
            .is_some_and(|(exp, _)| *exp > now)
    }

    fn snapshot_with_next(&self) -> (CuaActivityState, Option<tokio::time::Instant>) {
        let (has_session, has_lease, next_expiry) =
            self.prune_and_max_expiry(tokio::time::Instant::now());
        let emergency_stopped = self
            .pause
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_emergency_stopped();
        let session_locked = self
            .session_locked
            .load(std::sync::atomic::Ordering::Acquire);
        let in_flight = self
            .in_flight_calls
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        let active =
            !emergency_stopped && !session_locked && (in_flight || has_session || has_lease);
        let state = CuaActivityState {
            active,
            emergency_stopped,
            session_locked,
            escape_tap_available: self
                .escape_tap_available
                .load(std::sync::atomic::Ordering::Acquire),
            audit_error: self.desk.audit_error_code(),
        };
        (state, next_expiry)
    }

    fn snapshot(&self) -> CuaActivityState {
        self.snapshot_with_next().0
    }

    fn send_state(&self, next: CuaActivityState) {
        self.activity_tx.send_if_modified(|cur| {
            if *cur != next {
                *cur = next;
                true
            } else {
                false
            }
        });
    }

    fn schedule_expiry_timer(&self, next_expiry: Option<tokio::time::Instant>, abort_old: bool) {
        let mut slot = self.expiry_task.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = slot.take()
            && abort_old
        {
            old.abort();
        }
        if let Some(target) = next_expiry
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let handle = self.clone();
            *slot = Some(rt.spawn(async move {
                tokio::time::sleep_until(target + Duration::from_millis(1)).await;
                let (state, further) = handle.snapshot_with_next();
                handle.send_state(state);
                handle.live_frames_signal.bump();
                handle.schedule_expiry_timer(further, false);
            }));
        }
    }

    fn publish(&self) {
        let (state, next_expiry) = self.snapshot_with_next();
        self.send_state(state);
        self.schedule_expiry_timer(next_expiry, true);
    }

    fn touch_session(&self, thread: &ThreadId) {
        let exp = tokio::time::Instant::now() + Self::idle_window();
        self.session_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(thread.clone(), exp);
        self.publish();
        self.live_frames_signal.bump();
    }

    fn touch_lease(&self, thread: &ThreadId, wall_until: i64) {
        let exp = tokio::time::Instant::now() + Self::idle_window();
        {
            let mut map = self
                .lease_expiries
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.entry(thread.clone())
                .and_modify(|(e, w)| {
                    *e = (*e).max(exp);
                    *w = (*w).max(wall_until);
                })
                .or_insert((exp, wall_until));
        }
        self.publish();
        self.live_frames_signal.bump();
    }

    fn clear_thread(&self, thread: &ThreadId) {
        self.session_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.lease_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread);
        self.publish();
        self.live_frames_signal.bump();
    }

    fn clear_all(&self) {
        self.session_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.lease_expiries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.active_until
            .store(0, std::sync::atomic::Ordering::Release);
        self.publish();
        self.live_frames_signal.bump();
    }
}

/// True when a `list_windows({ pid })` reply was refused because the PID's app is outside the
/// driver's capability manifest (`bounded_resource_outside_manifest` or `outside_manifest`).
fn is_list_windows_manifest_refusal(envelope: &Value) -> bool {
    let Some(structured) = envelope
        .get("result")
        .and_then(|r| r.get("structuredContent"))
    else {
        return false;
    };
    let refusal_code = structured
        .get("refusal")
        .and_then(|r| r.get("code"))
        .and_then(Value::as_str)
        .or_else(|| structured.get("code").and_then(Value::as_str));
    if refusal_code == Some("bounded_resource_outside_manifest") {
        return true;
    }
    structured.get("detail").and_then(Value::as_str) == Some("outside_manifest")
}

/// Filters an unfiltered `list_windows({})` payload to rows matching `pid`, updating `count` and
/// `authoritative_window_ids` when present.
fn filter_listed_windows_by_pid(value: Option<&Value>, pid: u64) -> Option<Value> {
    let obj = value?.as_object()?;
    let rows = obj.get("windows")?.as_array()?;
    let mut kept_rows = Vec::new();
    let mut kept_ids = std::collections::HashSet::new();
    for row in rows {
        if row.get("pid").and_then(Value::as_u64) == Some(pid) {
            if let Some(wid) = row.get("window_id").and_then(Value::as_u64) {
                kept_ids.insert(wid);
            }
            kept_rows.push(row.clone());
        }
    }
    let mut next = obj.clone();
    if next.get("count").is_some_and(Value::is_number) {
        next.insert("count".into(), json!(kept_rows.len()));
    }
    if let Some(auth_ids) = next
        .get("authoritative_window_ids")
        .and_then(Value::as_array)
    {
        let filtered_ids: Vec<Value> = auth_ids
            .iter()
            .filter(|v| v.as_u64().is_some_and(|id| kept_ids.contains(&id)))
            .cloned()
            .collect();
        next.insert(
            "authoritative_window_ids".into(),
            Value::Array(filtered_ids),
        );
    }
    next.insert("windows".into(), Value::Array(kept_rows));
    Some(Value::Object(next))
}

type LiveTargetBoundsMap = HashMap<(ThreadId, u32, u64), super::desktop::frames::Rect>;

struct MonitoredHumanEvent {
    now: i64,
    at: i64,
    kind: super::input_log::InputKind,
}

/// Routes a human-input event observed by `InputMonitor` into `ScreenPause`, enforcing the
/// active lease window. Pre-monitor-start filtering is enforced monotonically inside `PolledKind`
/// (immune to backward wall-clock steps).
fn record_monitored_human_input(
    pause: &std::sync::Mutex<ScreenPause>,
    cursor_phases: &std::sync::RwLock<Option<ScreenCursorPhases>>,
    active_cursor_targets: &std::sync::Mutex<HashMap<(ThreadId, String), ScreenTargetRef>>,
    active_until: &std::sync::atomic::AtomicI64,
    live_control_state: &super::live_control::DesktopLiveControlState,
    event: MonitoredHumanEvent,
) -> bool {
    if event.now > active_until.load(std::sync::atomic::Ordering::Acquire)
        && !live_control_state.has_any_lease()
    {
        return false;
    }
    let paused = {
        let mut pause = pause.lock().unwrap_or_else(|e| e.into_inner());
        let _ = pause.human_input(event.now, &[(event.at, Some(event.kind))]);
        pause.is_paused()
    };
    if paused {
        // Privacy Rule 4: local desktop keyboard/pointer input ALWAYS wins over remote live view.
        live_control_state.revoke_all();
        pause_all_cursors_with(
            cursor_phases,
            active_cursor_targets,
            CursorHideReason::HumanInput,
        );
    }
    paused
}

#[derive(Clone)]
struct EngineStopHandle {
    desk: Arc<dyn ApprovalDesk>,
    inner: Arc<tokio::sync::Mutex<Inner>>,
    ready: Arc<std::sync::Mutex<Option<(std::time::Instant, AppReadiness)>>>,
    pause: Arc<std::sync::Mutex<ScreenPause>>,
    in_flight_threads: Arc<std::sync::Mutex<HashMap<ThreadId, usize>>>,
    pending_approval_count: Arc<std::sync::atomic::AtomicUsize>,
    embedded_callbacks: Arc<std::sync::Mutex<Option<DriverCallbacks>>>,
    active_kill: Arc<std::sync::Mutex<Option<DriverKillHandle>>>,
    capture_cancel_dirty: Arc<std::sync::atomic::AtomicBool>,
    unconfirmed_stop_fenced: Arc<std::sync::atomic::AtomicBool>,
    control_observer: Arc<std::sync::RwLock<Option<ControlStateObserver>>>,
    cursor_phases: Arc<std::sync::RwLock<Option<ScreenCursorPhases>>>,
    active_cursor_targets: Arc<std::sync::Mutex<HashMap<(ThreadId, String), ScreenTargetRef>>>,
    overlay_bridge: Arc<std::sync::Mutex<NativeOverlayBridge>>,
    activity: ActivityHandle,
    live_frames_signal: Arc<super::live_frames::LiveStateSignal>,
    live_control_state: Arc<super::live_control::DesktopLiveControlState>,
}

impl EngineStopHandle {
    fn publish_state(&self, state: goat2_contracts::ComputerUseControlState) {
        if let Some(observer) = self
            .control_observer
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            observer(state);
        }
        self.activity.publish();
    }

    /// Immediately records emergency stop, kills/aborts the active driver without waiting for
    /// `inner`, clears readiness cache, and notifies live control-state observers.
    fn trigger_emergency_stop_now(&self, reason: &str) -> (i64, String, bool, Vec<ThreadId>) {
        let now = now_ms();
        let normalized = if reason.trim().is_empty() {
            EMERGENCY_STOP_ESC_REASON.to_owned()
        } else {
            reason.trim().to_owned()
        };
        let newly_stopped = {
            let mut pause = self.pause.lock().unwrap_or_else(|e| e.into_inner());
            let was_stopped = pause.is_emergency_stopped();
            pause.emergency_stop(now, normalized.clone());
            !was_stopped
        };
        let inflight_threads: Vec<ThreadId> = self
            .in_flight_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        if let Some(mut kill) = self
            .active_kill
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            kill.kill_now();
        }
        self.activity.clear_all();
        *self.ready.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_active_for_suppression();
        pause_all_cursors_with(
            &self.cursor_phases,
            &self.active_cursor_targets,
            CursorHideReason::Ended,
        );
        self.publish_state(goat2_contracts::ComputerUseControlState {
            emergency_stopped: true,
            reason: Some(normalized.clone()),
            stopped_at: Some(now.max(0) as u64),
        });
        self.live_control_state.revoke_all();
        self.live_frames_signal.bump();
        (now, normalized, newly_stopped, inflight_threads)
    }

    async fn finish_cleanup_locked(
        &self,
        inner: &mut Inner,
        extra_threads: Vec<ThreadId>,
    ) -> Vec<ThreadId> {
        let mut halted: BTreeSet<ThreadId> = inner.leases.release_all().into_iter().collect();
        for thread in extra_threads {
            halted.insert(thread);
        }
        for (thread, _) in inner.bound.keys() {
            halted.insert(thread.clone());
        }
        for (thread, _) in &inner.pending_approvals {
            halted.insert(thread.clone());
        }
        inner.resume_cards.clear();
        inner.pending_approvals.clear();
        self.pending_approval_count
            .store(0, std::sync::atomic::Ordering::Release);
        *self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let confirmed = CuaAppEngine::stop_driver_and_monitor(
            &self.active_kill,
            &self.capture_cancel_dirty,
            &self.unconfirmed_stop_fenced,
            Duration::from_secs(5),
            inner,
        )
        .await;
        if !confirmed {
            inner.unconfirmed_stop_fence = true;
            self.unconfirmed_stop_fenced
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_active_for_suppression();
            hide_active_overlay_with_reason(&self.active_kill, "stop_unconfirmed");
            pause_all_cursors_with(
                &self.cursor_phases,
                &self.active_cursor_targets,
                CursorHideReason::Ended,
            );
            self.live_frames_signal.bump();
        }
        self.activity.clear_all();
        halted.into_iter().collect()
    }

    async fn record_emergency_stop_for(&self, halted: &[ThreadId], reason: &str) {
        for thread in halted {
            self.desk.record_emergency_stop(thread, reason).await;
        }
    }
}

pub struct CuaAppEngine {
    /// Host data dir for dynamic helper resolution & re-verification on every use;
    /// None in static unit tests constructed via [CuaAppEngine::new].
    data_dir: Option<std::path::PathBuf>,
    launch: Option<DriverLaunch>,
    probe: Option<DriverLaunch>,
    desk: Arc<dyn ApprovalDesk>,
    inner: Arc<tokio::sync::Mutex<Inner>>,
    ready: Arc<std::sync::Mutex<Option<(std::time::Instant, AppReadiness)>>>,
    /// Lock-free / non-blocking kill handle for the currently running driver so emergency stop
    /// cancels in-flight calls and terminates the child immediately before waiting on `inner`.
    active_kill: Arc<std::sync::Mutex<Option<DriverKillHandle>>>,
    /// Set when an in-flight capture (`get_window_state`) is cancelled/dropped before settling:
    /// keeps the overlay redacted (`build_overlay_show_command` returns `None`) and forces a clean
    /// driver restart on the next call so a late helper capture never paints the overlay.
    capture_cancel_dirty: Arc<std::sync::atomic::AtomicBool>,
    /// Cross-OS secure-input signal updated by helpers/drivers (essential on Windows/Linux where
    /// macOS `IsSecureEventInputEnabled()` is unavailable, and additive on macOS).
    driver_secure_input_active: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    secure_input_override: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    shutdown_timeout_override: std::sync::RwLock<Option<Duration>>,
    #[cfg(test)]
    crash_loop_cooldown_override: std::sync::RwLock<Option<Duration>>,
    #[cfg(test)]
    respawn_cap_override: std::sync::RwLock<Option<(usize, Duration)>>,
    #[cfg(test)]
    turn_ended_timeout_override: std::sync::RwLock<Option<Duration>>,
    /// Test-only: replaces the call deadline around driver startup with a trigger the test fires.
    #[cfg(test)]
    startup_deadline_trigger: std::sync::RwLock<Option<Arc<tokio::sync::Notify>>>,
    /// Optional explicit driver transport override (used by tests or unpackaged opt-out).
    transport_override: std::sync::RwLock<Option<DriverTransport>>,
    /// Most recent driver startup phase reached (for exact timeout diagnostics).
    startup_phase: Arc<StartupPhaseTracker>,
    /// Monotonic cross-OS daemon cursor frame emitter (`epoch`, `generation` per cursor key).
    cursor_emitter: Arc<tokio::sync::Mutex<HostCursorEmitter>>,
    /// Live control-state observer attached by the host to drive `HostFrame::ComputerUseState`.
    control_observer: Arc<std::sync::RwLock<Option<ControlStateObserver>>>,
    /// The host-wide screen pause, outside [Inner] so the human-input monitor judges events
    /// while an app call holds the engine.
    pause: Arc<std::sync::Mutex<ScreenPause>>,
    /// Events are judged until this wall ms: the lease idle window after the last admitted
    /// input, so a person using the Mac with no agent at work never pauses anything.
    active_until: Arc<std::sync::atomic::AtomicI64>,
    /// Per-thread monotonic expiry of active bound computer-use sessions (cleared on run end,
    /// `EndForeground`, stop, lock, or idle expiry).
    session_expiries: Arc<std::sync::Mutex<HashMap<ThreadId, tokio::time::Instant>>>,
    /// Per-thread monotonic + wall-ms expiry of admitted input leases.
    lease_expiries: Arc<std::sync::Mutex<HashMap<ThreadId, (tokio::time::Instant, i64)>>>,
    /// Single background timer waking at the latest active session/lease expiry to publish
    /// `CuaActivityState { active: false, .. }` automatically when idle.
    activity_expiry_task: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    /// Number of currently active computer-use driver calls (guard for the fd 3 Esc listener).
    in_flight_calls: Arc<std::sync::atomic::AtomicUsize>,
    /// Reference-counted active threads for in-flight computer-use calls.
    in_flight_threads: Arc<std::sync::Mutex<HashMap<ThreadId, usize>>>,
    /// Lock-free mirror of `inner.pending_approvals.len()` so `personStop` is accepted while an
    /// approval prompt is pending (`DF-705`).
    pending_approval_count: Arc<std::sync::atomic::AtomicUsize>,
    /// Active safety callbacks (`on_emergency_stop` / `on_human_input`) retained for
    /// `EmbeddedDaemon` drivers (`WL-106`/`WL-207`).
    embedded_callbacks: Arc<std::sync::Mutex<Option<DriverCallbacks>>>,
    /// Host strict-input-guards toggle (default `true`, matching v1 strict-by-default) (`DF-411`).
    strict_input_guards_default: Arc<std::sync::atomic::AtomicBool>,
    /// True while the OS session is locked (screen lock / sleep / user switched away).
    session_locked: Arc<std::sync::atomic::AtomicBool>,
    /// Whether macOS Input Monitoring (physical Esc tap) is currently known to be available
    /// for the process that actually owns the event tap (the helper when using a helper, else host).
    escape_tap_available: Arc<std::sync::atomic::AtomicBool>,
    /// Live broadcast of `CuaActivityState` for lifecycle status & NDJSON event stream.
    activity_tx: tokio::sync::watch::Sender<CuaActivityState>,
    /// Timeout waiting for fd 3 overlay hide `ack` before screenshot capture (default 250ms).
    overlay_hide_ack_timeout: std::sync::RwLock<Duration>,
    /// Per-input RPC deadline cap (default 12s, C1) so a wedged macOS AX call never stalls the
    /// whole cell for 30s+.
    input_rpc_timeout: std::sync::RwLock<Duration>,
    /// The last readiness found only the helper's grants missing; calls wait for them.
    grants_missing: std::sync::atomic::AtomicBool,
    /// The grants arrived: the running driver (started without them) is replaced.
    restart_driver: std::sync::atomic::AtomicBool,
    /// Lock-free mirror of `Inner::unconfirmed_stop_fence` for readiness and diagnostics.
    unconfirmed_stop_fenced: Arc<std::sync::atomic::AtomicBool>,
    /// Runs whose helper already raised macOS's prompts (once per thread and run).
    prompted: std::sync::Mutex<HashSet<(ThreadId, RunId)>>,
    /// Runs whose person declined computer use: refused for the rest of the run, even if the
    /// grants arrive through another run.
    declined: std::sync::Mutex<HashSet<(ThreadId, RunId)>>,
    /// The desktop's permission guide, attached by server.rs after the host opens.
    guide: std::sync::OnceLock<Arc<dyn PermissionGuide>>,
    /// Per-session 1x Screen Recording permission guide gate (`DF-703`): prevents repeated CUA
    /// calls in the same session from re-triggering Screen Recording guide / OS TCC prompt loops.
    screen_recording_guide_gate: super::permissions::ScreenRecordingGuideGate,
    /// Persisted `HostSettings.computer_use_enabled` live watch (defaults to enabled when unattached).
    settings:
        std::sync::RwLock<Option<tokio::sync::watch::Receiver<goat2_contracts::HostSettings>>>,
    /// Fallback enabled flag for unit tests without a settings watch (default true).
    enabled_default: std::sync::atomic::AtomicBool,
    /// Host-owned native cursor configuration synchronized to the driver.
    cursor_config: std::sync::RwLock<HostCursorConfig>,
    /// Host-owned agent cursor phase tracker for live cursor snapshot emissions.
    cursor_phases: Arc<std::sync::RwLock<Option<ScreenCursorPhases>>>,
    /// Live CUA cursor targets keyed by `(thread, target_id)` for pause/stop cleanup.
    active_cursor_targets: Arc<std::sync::Mutex<HashMap<(ThreadId, String), ScreenTargetRef>>>,
    /// Host-side native fd 3 overlay translator and target binding table.
    overlay_bridge: Arc<std::sync::Mutex<NativeOverlayBridge>>,
    /// True once `CursorHub`'s native overlay sink is wired into `handle_cursor_phase_event`.
    overlay_hub_wired: std::sync::atomic::AtomicBool,
    /// Lock-free mirror of active bound desktop windows per thread for live preview frames.
    live_targets: Arc<std::sync::Mutex<HashMap<ThreadId, Vec<super::live_frames::LiveTargetInfo>>>>,
    /// Lock-free mirror of logical window bounds per `(thread, pid, window_id)` for frame viewport
    /// scaling and pointer coordinate mapping.
    live_target_bounds: Arc<std::sync::Mutex<LiveTargetBoundsMap>>,
    /// Lock-free per-thread mirror of explicitly approved app keys for live preview frame gate checks.
    live_approved: Arc<std::sync::Mutex<HashMap<ThreadId, BTreeSet<String>>>>,
    /// Lock-free per-thread mirror of explicitly denied app keys for the active run.
    live_denied: Arc<std::sync::Mutex<HashMap<ThreadId, BTreeSet<String>>>>,
    /// Lock-free per-thread mirror of whether the active run is person-started (required for FullAccess).
    live_person_runs: Arc<std::sync::Mutex<HashMap<ThreadId, bool>>>,
    /// Synchronous gate-generation signal bumped whenever bound windows, pause, stop, lock,
    /// activity, mode, or approvals change.
    live_frames_signal: Arc<super::live_frames::LiveStateSignal>,
    /// Shared synchronous takeover lease table for paired-person desktop live-view control.
    live_control_state: Arc<super::live_control::DesktopLiveControlState>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn deadline_ms(deadline: tokio::time::Instant) -> i64 {
    now_ms()
        + deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .as_millis() as i64
}

fn instant_of(deadline_ms: i64) -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_millis((deadline_ms - now_ms()).max(0) as u64)
}

/// Static host guidance keyed by a structured `ScreenRunError.detail` token so guard and
/// validation refusals preserve actionable next steps without ever exposing runtime text.
fn static_detail_text(detail: &str) -> Option<(&'static str, &'static str)> {
    match detail {
        "type_replace_unsupported" => Some((
            "Use setValue(target, text) to replace a field's whole value; type() inserts at the cursor.",
            "Call setValue(target, text) instead of type(..., { replace: true }).",
        )),
        "clipboard_paste_blocked" => Some((
            "Paste would insert the person's clipboard; nothing was sent.",
            "Insert text with type(text, target) or setValue(target, text); never paste the person's clipboard.",
        )),
        "no_visible_click_bounds" => Some((
            "Target element has no visible click bounds; nothing was sent.",
            "Scroll the element into view with scroll(target, dir) or observe() again.",
        )),
        "table_cell_not_editing" => Some((
            "Target is a name cell in a list or table that is not being edited; nothing was sent.",
            "Press Enter on the cell to start editing, call observe() again, then type into the focused field.",
        )),
        "chat_point_refused" => Some((
            "Pointer coordinates and drag are refused in chat apps because they cannot be checked for a send button.",
            "Call observe() and target elements by number or id instead of coordinates.",
        )),
        "chat_unaddressed_refused" => Some((
            "In chat apps, keys without a target go to whatever has focus, often the message field.",
            "Pass an observed target element (number, handle, or { id }) to type() or press().",
        )),
        "chat_send_requires_flag" => Some((
            "This action can send a message in a chat app; nothing was sent.",
            "If the person explicitly asked you to send it, call it again with { send: true }; otherwise leave the draft in place.",
        )),
        "wait_unsupported_key" => Some((
            "waitFor received an unsupported condition key; nothing was sent.",
            "Use only {role?, name?, value?, enabled?, selected?, gone?} or {window} (plus optional timeoutMs).",
        )),
        "wait_expectation_invalid" => Some((
            "Wait for {role?, name?, value?, enabled?, selected?} or {window}.",
            "Pass at least one element selector/state field or window: 'exists' | 'gone' | 'hidden'.",
        )),
        "wait_gone_invalid" => Some((
            "Use gone: true with role or name (name also matches values).",
            "Pass { gone: true, role?, name? } without value, window, enabled, or selected.",
        )),
        "menu_path_invalid" => Some((
            "Name the menu path, such as ['File', 'Open…'].",
            "Pass a non-empty array of menu item strings (1..=16 items).",
        )),
        "window_gone" => Some((
            "That window is closed.",
            "Call screen.discover() and bind an open window.",
        )),
        "outside_manifest" => super::refusal_routing::static_app_error_text("outside_manifest"),
        "automation_not_allowed" => {
            super::refusal_routing::static_app_error_text("automation_not_allowed")
        }
        "automation_pending" => super::refusal_routing::static_app_error_text("automation_pending"),
        _ => None,
    }
}

/// The static text the port allows for each ScreenRunError code (dynamic detail stays in the
/// host's own log).
fn static_text(code: &str) -> (&'static str, &'static str) {
    if let Some(pair) = super::refusal_routing::static_app_error_text(code) {
        return pair;
    }
    match code {
        "invalid_argument" => (
            "The call's arguments are not valid.",
            "Check the arguments against the screen API and call again.",
        ),
        "stale_reference" => (
            "The target or element is from an older read.",
            "Observe the window again and use the new references.",
        ),
        "target_missing" => (
            "The window or element is gone.",
            "Call screen.discover() and bind a window that exists.",
        ),
        "target_ambiguous" => (
            "More than one window or element matches.",
            "Call screen.discover() and bind by windowId.",
        ),
        "unsupported" => (
            "This is not supported here.",
            "Use another screen method for this step.",
        ),
        "permission_denied" => (
            "OS permission or security policy refused the call.",
            "Check whether an OS TCC permission or explicit user confirmation is required before continuing.",
        ),
        "unknown_outcome" => (
            "The input may have reached the app; its outcome is unknown.",
            "Observe the window before doing anything else; do not resend it unchanged.",
        ),
        "user_interacting" => (
            "A person is using the screen.",
            "Wait until the person is done, then observe and call again.",
        ),
        "user_in_control" => (
            "The person is currently controlling this app from live view.",
            "Wait until the person gives back control, then observe and continue.",
        ),
        "screen_locked" => (
            "The screen is locked.",
            "Ask the person to unlock the screen, then observe and call again.",
        ),
        "stopped_by_person" => (
            "A person stopped computer use.",
            "Wait for the person, then make a new request.",
        ),
        "timeout" | "deadline" => (
            "The call ran out of time.",
            "Observe the window, then call again with fewer steps or a shorter wait.",
        ),
        "unavailable" => (
            "Computer use is temporarily unavailable.",
            "Wait briefly, observe the desktop, and try again.",
        ),
        "not_run" => (
            "An earlier call in this cell failed, so this call did not run.",
            "Observe in a new cell before acting again.",
        ),
        "downstream_failure" => (
            "The desktop driver reported a failure.",
            "Check effectStarted, observe the window, and retry or switch approach.",
        ),
        _ => (
            "The app call did not complete.",
            "Observe the desktop and try again.",
        ),
    }
}

/// Maps a ScreenRunError to the port's static AppError; an effect that may have started stays
/// possibly started (Unknown), never nothing sent.
pub fn app_error(error: &ScreenRunError) -> AppError {
    let effect = if error.effect_started || error.safety.as_ref().is_some_and(|s| s.possible_commit)
    {
        Effect::Unknown
    } else {
        Effect::NotSent
    };
    tracing::debug!(target: "goat2_host::cua::engine", code = error.code, detail = %error.next_step, "app call refused or failed");
    #[cfg(test)]
    eprintln!(
        "app_error: {} | {} | {:?}",
        error.code, error.next_step, error.evidence
    );
    let detail_pair = error.detail.as_deref().and_then(static_detail_text);
    let (default_msg, default_next) = static_text(error.code);
    let (message, next_step) = match (error.public_message, detail_pair) {
        (Some(msg), Some((_, detail_next))) => (msg, detail_next),
        (Some(msg), None) => {
            let next = if error.code == "unsupported" && error.detail.is_none() {
                "Use observe(), observe({after}) or observe({query}) instead."
            } else {
                default_next
            };
            (msg, next)
        }
        (None, Some((detail_msg, detail_next))) => (detail_msg, detail_next),
        (None, None) => (default_msg, default_next),
    };
    let mut out = AppError::new(error.code, message, effect)
        .with_next_step(next_step)
        .with_recovery_action(error.effective_recovery_action().as_str());
    if let Some(refused) = error.refused {
        out = out.with_refused(refused);
    }
    if let Some(detail) = error.detail.as_deref().and_then(SafeRefusalCode::parse) {
        out = out.with_detail(detail);
    }
    out
}

fn not_sent(code: &'static str, message: &'static str, next_step: &'static str) -> AppError {
    AppError::new(code, message, Effect::NotSent).with_next_step(next_step)
}

/// G36: the person declined computer use for this run.
fn permission_declined() -> AppError {
    not_sent(
        "computer_use_permission_declined",
        "The person declined computer use for this run.",
        "Do not use apps in this run; tell the person what you needed them for.",
    )
}

/// A focus landed when either the driver's focused or its focus_confirmed flag is true.
fn focus_landed(value: &Value) -> bool {
    value.get("focused") == Some(&Value::Bool(true))
        || value.get("focus_confirmed") == Some(&Value::Bool(true))
}

/// The launch the person approved names one bundle: only that bundle id (and bind) reaches the
/// planner, so a cell's path, prefer_path, launch_path or name can never open another app that
/// the host's shared driver manifest admitted for a different conversation.
fn launch_args(bundle_id: &str, args: &Value) -> Value {
    json!({"bundle_id": bundle_id, "bind": args.get("bind") == Some(&Value::Bool(true))})
}

#[cfg(target_os = "macos")]
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// HIToolbox: true while any process has secure event input on (a focused password or other
    /// secure field, or an app's own secure mode).
    fn IsSecureEventInputEnabled() -> u8;
}

/// Whether secure input is on anywhere on this Mac: no picture is taken then (in addition to
/// the driver's own secure_input_active / secure_field refusals).
pub fn secure_input_active() -> bool {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: a read-only query of the window server's state, no arguments.
        unsafe { IsSecureEventInputEnabled() != 0 }
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

fn secure_refusal() -> AppError {
    not_sent(
        "secure_input_active",
        "A secure field or secure input mode is active; no picture was taken.",
        "Wait until secure input ends, then call again.",
    )
}

fn redaction_failed_refusal(reason: &str) -> AppError {
    tracing::warn!(
        target: "goat2_host::cua::engine",
        reason,
        "refusing screenshot: pixel redaction failed closed"
    );
    let mut err = AppError::new(
        "secure_input_active",
        "redaction_failed: sensitive fields could not be redacted from the screenshot; image dropped.",
        Effect::NotSent,
    )
    .with_next_step(
        "Re-observe the window or wait until sensitive fields are hidden, then try again.",
    );
    if let Some(detail) = SafeRefusalCode::parse("redaction_failed") {
        err = err.with_detail(detail);
    }
    err
}

fn screenshot_redact_coord_space(
    metadata: &Value,
    shot_basis: Option<super::desktop::frames::Rect>,
) -> Option<RedactCoordSpace> {
    let region = metadata.get("region").and_then(Value::as_object);
    let width = region
        .and_then(|r| r.get("width"))
        .and_then(Value::as_f64)
        .or_else(|| shot_basis.map(|b| b.w))?;
    let height = region
        .and_then(|r| r.get("height"))
        .and_then(Value::as_f64)
        .or_else(|| shot_basis.map(|b| b.h))?;
    (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0).then_some(
        RedactCoordSpace::WindowPoints {
            window_width: width,
            window_height: height,
        },
    )
}

fn push_unique_redact_rect(out: &mut Vec<RedactRect>, rect: RedactRect) {
    if rect.is_empty() {
        return;
    }
    let already_present = out.iter().any(|existing| {
        (existing.x - rect.x).abs() < 0.5
            && (existing.y - rect.y).abs() < 0.5
            && (existing.width - rect.width).abs() < 0.5
            && (existing.height - rect.height).abs() < 0.5
    });
    if !already_present {
        out.push(rect);
    }
}

/// Extracts secure-element redaction rects from a screenshot capture reply (`capture == true`),
/// converting screen-absolute `elements[].frame` coordinates into window-local logical points
/// relative to `map["window_bounds"]` / `map["region"]` / `shot_basis`, failing closed via
/// `basis_unknown_with_secure` when the window origin is missing, invalid, or resized.
fn extract_capture_reply_secure_state(
    map: &mut Map<String, Value>,
    shot_basis: Option<super::desktop::frames::Rect>,
) -> (Vec<RedactRect>, bool, bool) {
    let _ = scrub_secure_elements_in_tree(map);
    let focused_secure = has_focused_secure_element(map);
    let mut rects = Vec::new();
    let mut basis_unknown_with_secure = false;
    let raw_element_rects = extract_secure_redact_rects(map);
    if !raw_element_rects.is_empty() {
        let origin = map
            .get("window_bounds")
            .and_then(super::desktop::frames::bounds_of)
            .or_else(|| {
                map.get("region")
                    .and_then(super::desktop::frames::bounds_of)
            })
            .or(shot_basis);
        let valid_origin = origin.filter(|o| {
            o.x.is_finite()
                && o.y.is_finite()
                && o.w.is_finite()
                && o.h.is_finite()
                && o.w > 0.0
                && o.h > 0.0
        });
        if let Some(orig) = valid_origin {
            if shot_basis
                .is_some_and(|sb| (orig.w - sb.w).abs() > 1.0 || (orig.h - sb.h).abs() > 1.0)
            {
                basis_unknown_with_secure = true;
            } else {
                for r in raw_element_rects {
                    push_unique_redact_rect(
                        &mut rects,
                        RedactRect {
                            x: r.x - orig.x,
                            y: r.y - orig.y,
                            width: r.width,
                            height: r.height,
                        },
                    );
                }
            }
        } else {
            basis_unknown_with_secure = true;
        }
    }
    for existing in extract_existing_redact_rects(map) {
        push_unique_redact_rect(&mut rects, existing);
    }
    (rects, focused_secure, basis_unknown_with_secure)
}

/// Collects window-local secure-element redaction rects (and focused-secure / unknown-basis flags)
/// from the bound window's active observation tree and cached element frames.
fn collect_bound_window_secure_state(
    bound: Option<&BoundWindow>,
    shot_basis: Option<super::desktop::frames::Rect>,
) -> (Vec<RedactRect>, bool, bool) {
    let Some(bound) = bound else {
        return (Vec::new(), false, false);
    };
    let mut rects = Vec::new();
    let mut focused_secure = false;
    let mut basis_unknown_with_secure = false;
    let same_size = |orig: super::desktop::frames::Rect, shot: super::desktop::frames::Rect| {
        (orig.w - shot.w).abs() <= 1.0 && (orig.h - shot.h).abs() <= 1.0
    };

    if let Some(kept) = bound.last_tree.as_ref()
        && Some(kept.base.as_str()) == bound.observation_id.as_deref()
    {
        if has_focused_secure_element(&kept.state) {
            focused_secure = true;
        }
        let raw_rects = extract_secure_redact_rects(&kept.state);
        if !raw_rects.is_empty() {
            let tree_origin = kept
                .state
                .get("window_bounds")
                .and_then(super::desktop::frames::bounds_of)
                .or(bound.frames_basis)
                .or(shot_basis);
            if let Some(origin) = tree_origin {
                if shot_basis.is_some_and(|sb| !same_size(origin, sb)) {
                    basis_unknown_with_secure = true;
                } else {
                    for r in raw_rects {
                        push_unique_redact_rect(
                            &mut rects,
                            RedactRect {
                                x: r.x - origin.x,
                                y: r.y - origin.y,
                                width: r.width,
                                height: r.height,
                            },
                        );
                    }
                }
            } else {
                basis_unknown_with_secure = true;
            }
        }
    }

    if let (Some(frames), Some(elements)) =
        (bound.frames.as_ref(), bound.elements_by_token.as_ref())
    {
        for (token, placed) in frames.iter() {
            let Some(elem) = elements.get(token) else {
                continue;
            };
            if !is_secure_role_or_subrole(&elem.role, &elem.subrole) {
                continue;
            }
            let origin = placed.window.or(bound.frames_basis).or(shot_basis);
            if let Some(origin) = origin {
                if shot_basis.is_some_and(|sb| !same_size(origin, sb)) {
                    basis_unknown_with_secure = true;
                } else {
                    push_unique_redact_rect(
                        &mut rects,
                        RedactRect {
                            x: placed.frame.x - origin.x,
                            y: placed.frame.y - origin.y,
                            width: placed.frame.w,
                            height: placed.frame.h,
                        },
                    );
                }
            } else {
                basis_unknown_with_secure = true;
            }
        }
    }

    (rects, focused_secure, basis_unknown_with_secure)
}

/// Watches secure input for the whole length of a capture: a thread polls it every 5 ms from
/// before the driver is asked until the watch is read (or dropped with a cancelled call), so a
/// secure field focused for a moment between the checks before and after still drops the frame.
struct SecureWatch {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl SecureWatch {
    const POLL: Duration = Duration::from_millis(5);

    #[cfg(test)]
    fn start(probe: fn() -> bool) -> Self {
        Self::start_with(probe)
    }

    fn start_with(probe: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let seen = std::sync::Arc::new(AtomicBool::new(probe()));
        let (thread_stop, thread_seen) = (stop.clone(), seen.clone());
        let spawned = std::thread::Builder::new()
            .name("cua-secure-watch".into())
            .spawn(move || {
                while !thread_stop.load(Ordering::Acquire) {
                    if probe() {
                        thread_seen.store(true, Ordering::Release);
                    }
                    std::thread::sleep(Self::POLL);
                }
            });
        if spawned.is_err() {
            // No watcher means no proof: the frame is refused.
            seen.store(true, Ordering::Release);
        }
        Self { stop, seen }
    }

    /// Stops the watch; true when secure input was on at any sample, including a last one now.
    fn finish(self, probe: impl FnOnce() -> bool) -> bool {
        use std::sync::atomic::Ordering;
        self.stop.store(true, Ordering::Release);
        self.seen.load(Ordering::Acquire) || probe()
    }
}

/// One agent input call's span in the screen pause, ended when dropped.
struct CallSpan {
    pause: Arc<std::sync::Mutex<ScreenPause>>,
    owner: String,
    call: String,
}

impl Drop for CallSpan {
    fn drop(&mut self) {
        self.pause
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .agent_input_ended(&self.owner, &self.call, now_ms());
    }
}

impl Drop for SecureWatch {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Tracks an active computer-use driver call so the fd 3 Esc listener ignores routine Esc
/// presses when computer use is idle and immediately halts in-flight calls when active.
struct InFlightGuard {
    counter: Arc<std::sync::atomic::AtomicUsize>,
    threads: Arc<std::sync::Mutex<HashMap<ThreadId, usize>>>,
    thread: ThreadId,
    activity: ActivityHandle,
}

impl InFlightGuard {
    fn enter(
        counter: &Arc<std::sync::atomic::AtomicUsize>,
        threads: &Arc<std::sync::Mutex<HashMap<ThreadId, usize>>>,
        thread: ThreadId,
        activity: ActivityHandle,
    ) -> Self {
        counter.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        *threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(thread.clone())
            .or_insert(0) += 1;
        activity.publish();
        Self {
            counter: counter.clone(),
            threads: threads.clone(),
            thread,
            activity,
        }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.counter
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        let mut threads = self.threads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = threads.get_mut(&self.thread) {
            if *count <= 1 {
                threads.remove(&self.thread);
            } else {
                *count -= 1;
            }
        }
        drop(threads);
        self.activity.publish();
    }
}

/// RAII guard that holds `NativeOverlayBridge::capturing > 0` across a screenshot capture
/// so no concurrent `CursorPhaseEvent` or settings redraw can overtake the capture hide on fd 3.
///
/// Fail closed: the overlay comes back only through `finish_and_send`, which the observe path
/// calls after the capture settled AND `SecureWatch` + `evaluate_capture_privacy` returned
/// `Allowed`. Every other exit (`suppress`, `abort_hide_unconfirmed`, or dropping the guard
/// when a task cancels mid-hide or mid-capture) leaves the capture window without a redraw,
/// clears the bridge's active owner and sends an explicit hide; a drop after `get_window_state`
/// was dispatched also marks `capture_cancel_dirty` so the overlay stays redacted until the
/// unsettled driver is shut down.
struct CaptureOverlayGuard {
    bridge: Arc<std::sync::Mutex<NativeOverlayBridge>>,
    active_kill: Arc<std::sync::Mutex<Option<DriverKillHandle>>>,
    capture_cancel_dirty: Arc<std::sync::atomic::AtomicBool>,
    finished: bool,
    hide_confirmed: bool,
    capture_started: bool,
}

impl CaptureOverlayGuard {
    fn enter_and_enqueue(
        bridge: Arc<std::sync::Mutex<NativeOverlayBridge>>,
        active_kill: Arc<std::sync::Mutex<Option<DriverKillHandle>>>,
        capture_cancel_dirty: Arc<std::sync::atomic::AtomicBool>,
        driver: &CuaDriver,
    ) -> (Self, PendingOverlayWait, Value) {
        let mut guard = bridge.lock().unwrap_or_else(|e| e.into_inner());
        let (hide_cmd, _was_visible) = guard.begin_capture();
        let wait = driver.enqueue_overlay_wait(hide_cmd.clone());
        drop(guard);
        (
            Self {
                bridge,
                active_kill,
                capture_cancel_dirty,
                finished: false,
                hide_confirmed: false,
                capture_started: false,
            },
            wait,
            hide_cmd,
        )
    }

    fn mark_hide_confirmed(&mut self) {
        self.hide_confirmed = true;
    }

    /// Called right before `get_window_state` is dispatched.
    fn mark_capture_started(&mut self) {
        self.capture_started = true;
    }

    /// Leaves the capture window without a redraw and without a privacy hide (the driver is
    /// being dropped, which resets the bridge anyway).
    fn disarm_without_restore(mut self) {
        self.finished = true;
        self.bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel_capture(!self.hide_confirmed);
    }

    /// The helper did not confirm the capture hide: the panel may still be on screen.
    fn abort_hide_unconfirmed(mut self) {
        self.finished = true;
        Self::suppress_bridge(&self.bridge, &self.active_kill, true, "capture");
    }

    /// Leaves the capture window and keeps the overlay hidden (capture error, privacy refusal).
    fn suppress(mut self, reason: &'static str) {
        self.finished = true;
        Self::suppress_bridge(
            &self.bridge,
            &self.active_kill,
            !self.hide_confirmed,
            reason,
        );
    }

    fn suppress_bridge(
        bridge: &std::sync::Mutex<NativeOverlayBridge>,
        active_kill: &std::sync::Mutex<Option<DriverKillHandle>>,
        hide_unconfirmed: bool,
        reason: &str,
    ) {
        let mut bridge = bridge.lock().unwrap_or_else(|e| e.into_inner());
        // Clear first: cancel_capture(true) then records that the panel may still be visible.
        bridge.clear_active_for_suppression();
        bridge.cancel_capture(hide_unconfirmed);
        hide_active_overlay_with_reason(active_kill, reason);
    }

    /// Restores the overlay after the picture was allowed; the caller has already checked that
    /// no overlay suppression applies.
    fn finish_and_send(
        mut self,
        read_config: impl FnOnce() -> HostCursorConfig,
        driver: &CuaDriver,
    ) -> bool {
        self.finished = true;
        let mut guard = self.bridge.lock().unwrap_or_else(|e| e.into_inner());
        let config = read_config();
        if let Some(cmd) = guard.end_capture(&config) {
            driver.send_overlay(cmd);
            true
        } else {
            false
        }
    }
}

impl Drop for CaptureOverlayGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        if self.capture_started {
            self.capture_cancel_dirty
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Self::suppress_bridge(
            &self.bridge,
            &self.active_kill,
            !self.hide_confirmed,
            "capture_cancelled",
        );
    }
}

/// RAII guard that records the active input tool verb on `NativeOverlayBridge` and clears it
/// when the input call completes or is cancelled.
struct OverlayToolGuard {
    bridge: Arc<std::sync::Mutex<NativeOverlayBridge>>,
    thread: ThreadId,
    target_id: String,
}

impl Drop for OverlayToolGuard {
    fn drop(&mut self) {
        self.bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_target_tool(&self.thread, &self.target_id, None);
    }
}

/// RAII drop guard armed when `send_input_raw` transitions the native overlay to `"acting"`.
/// Disarmed on normal completion (which transitions directly to `"resting"`), and on early
/// drop/cancellation sends `"resting"` (or `"hide"` if emergency-stopped/paused/locked, stop
/// fenced or capture-cancel dirty) via `active_kill`'s `overlay_tx` without needing to acquire
/// `inner`.
struct OverlayActingGuard {
    armed: bool,
    active_kill: Arc<std::sync::Mutex<Option<DriverKillHandle>>>,
    pause: Arc<std::sync::Mutex<ScreenPause>>,
    session_locked: Arc<std::sync::atomic::AtomicBool>,
    capture_cancel_dirty: Arc<std::sync::atomic::AtomicBool>,
    unconfirmed_stop_fenced: Arc<std::sync::atomic::AtomicBool>,
    /// Secure input probe (a password field is focused somewhere): sampled at drop time.
    secure_input: Arc<dyn Fn() -> bool + Send + Sync>,
    resting_command: Value,
}

impl OverlayActingGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for OverlayActingGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let (emergency_stopped, paused) = {
            let pause = self.pause.lock().unwrap_or_else(|e| e.into_inner());
            (pause.is_emergency_stopped(), pause.is_paused())
        };
        let locked = self
            .session_locked
            .load(std::sync::atomic::Ordering::Acquire);
        let redacted = self
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire)
            || self
                .unconfirmed_stop_fenced
                .load(std::sync::atomic::Ordering::Acquire);
        if let Some(kill) = self
            .active_kill
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            if emergency_stopped {
                kill.send_overlay_hide();
            } else if locked {
                kill.send_overlay_hide_with_reason("screen_locked");
            } else if paused {
                kill.send_overlay_hide_with_reason("human_input");
            } else if redacted {
                kill.send_overlay_hide_with_reason("capture_cancelled");
            } else if (self.secure_input)() {
                kill.send_overlay_hide_with_reason("secure_input");
            } else {
                kill.send_overlay_command(self.resting_command.clone());
            }
        }
    }
}

impl Drop for CuaAppEngine {
    fn drop(&mut self) {
        if let Some(task) = self
            .activity_expiry_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            task.abort();
        }
    }
}

/// The driver as the observe path reads it.
struct ObserveVia<'a> {
    engine: &'a CuaAppEngine,
    driver: &'a CuaDriver,
    session: String,
    timed_out: std::sync::atomic::AtomicBool,
    settled: std::sync::atomic::AtomicU64,
    session_revived: std::sync::atomic::AtomicBool,
    session_dead_unrevived: std::sync::atomic::AtomicBool,
}

impl<'a> ObserveVia<'a> {
    fn new(engine: &'a CuaAppEngine, driver: &'a CuaDriver, session: String) -> Self {
        Self {
            engine,
            driver,
            session,
            timed_out: std::sync::atomic::AtomicBool::new(false),
            settled: std::sync::atomic::AtomicU64::new(0),
            session_revived: std::sync::atomic::AtomicBool::new(false),
            session_dead_unrevived: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn note_reply(&self, envelope: &Value) -> bool {
        if is_driver_call_timed_out(envelope) {
            self.timed_out
                .store(true, std::sync::atomic::Ordering::Release);
        } else if envelope.get("status").and_then(Value::as_str) == Some("settled") {
            self.settled
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        self.engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, envelope)
    }

    fn snapshot(&self) -> (bool, u64, bool, bool) {
        (
            self.timed_out.load(std::sync::atomic::Ordering::Acquire),
            self.settled.load(std::sync::atomic::Ordering::Acquire),
            self.session_revived
                .load(std::sync::atomic::Ordering::Acquire),
            self.session_dead_unrevived
                .load(std::sync::atomic::Ordering::Acquire),
        )
    }

    fn apply_stats(inner: &mut Inner, timed_out: bool, settled: u64) {
        if timed_out {
            inner.timeout_suspect = true;
        }
        if settled > 0 {
            inner.answered_calls_in_generation =
                inner.answered_calls_in_generation.saturating_add(settled);
            inner.zero_rt_consecutive_crashes = 0;
        }
    }
}

#[async_trait]
impl ObserveDriver for ObserveVia<'_> {
    async fn read(
        &self,
        _bound: &mut BoundWindow,
        args: Value,
        deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        let forwarded = with_cursor_session_for(args, &self.session);
        let deadline = instant_of(deadline_ms);
        let mut reply = self
            .driver
            .call_envelope("get_window_state", forwarded.clone(), deadline)
            .await;
        if self.note_reply(&reply.envelope) {
            return Err(Box::new(fail(
                "stopped_by_person",
                "Stopped computer use (Esc).",
            )));
        }
        if !is_driver_connection_lost(&reply.envelope) && is_session_dead_envelope(&reply.envelope)
        {
            if self
                .engine
                .revive_session_on_driver(self.driver, &self.session, deadline)
                .await
            {
                self.session_revived
                    .store(true, std::sync::atomic::Ordering::Release);
                reply = self
                    .driver
                    .call_envelope("get_window_state", forwarded, deadline)
                    .await;
                if self.note_reply(&reply.envelope) {
                    return Err(Box::new(fail(
                        "stopped_by_person",
                        "Stopped computer use (Esc).",
                    )));
                }
            } else {
                self.session_dead_unrevived
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
        Ok(reply)
    }
    async fn list_windows(
        &self,
        pid: u64,
        deadline_ms: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        let deadline = instant_of(deadline_ms);
        let mut reply = self
            .driver
            .call_envelope("list_windows", json!({"pid": pid}), deadline)
            .await;
        if self.note_reply(&reply.envelope) {
            return Err(Box::new(fail(
                "stopped_by_person",
                "Stopped computer use (Esc).",
            )));
        }
        if !is_driver_connection_lost(&reply.envelope) && is_session_dead_envelope(&reply.envelope)
        {
            if self
                .engine
                .revive_session_on_driver(self.driver, &self.session, deadline)
                .await
            {
                self.session_revived
                    .store(true, std::sync::atomic::Ordering::Release);
                reply = self
                    .driver
                    .call_envelope("list_windows", json!({"pid": pid}), deadline)
                    .await;
                if self.note_reply(&reply.envelope) {
                    return Err(Box::new(fail(
                        "stopped_by_person",
                        "Stopped computer use (Esc).",
                    )));
                }
            } else {
                self.session_dead_unrevived
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
        Ok(reply)
    }
    fn now_ms(&self) -> i64 {
        now_ms()
    }
    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
}

/// The driver as the launch path reads it.
struct LaunchVia<'a> {
    engine: &'a CuaAppEngine,
    driver: &'a CuaDriver,
    generation: u64,
    session: String,
    deadline: tokio::time::Instant,
    session_revived: std::sync::atomic::AtomicBool,
    session_dead_unrevived: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl super::desktop::launch::LaunchDriver for LaunchVia<'_> {
    async fn current_control(&self) -> Result<Option<String>, Box<ScreenRunError>> {
        // GOAT 2 has one control per host driver; its generation names it.
        Ok(Some(format!("driver:{}", self.generation)))
    }
    async fn request(
        &self,
        tool: &str,
        args: Value,
        _generation: Option<u64>,
    ) -> Result<(EnvelopeReply, u64), Box<ScreenRunError>> {
        let forwarded = if matches!(tool, "list_apps" | "list_windows" | "check_permissions") {
            args
        } else {
            with_cursor_session_for(args, &self.session)
        };
        let mut reply = self
            .driver
            .call_envelope(tool, forwarded.clone(), self.deadline)
            .await;
        if self
            .engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
        {
            return Err(Box::new(fail(
                "stopped_by_person",
                "Stopped computer use (Esc).",
            )));
        }
        if !is_driver_connection_lost(&reply.envelope)
            && is_session_dead_envelope(&reply.envelope)
            && !driver_outcome_safety(Some(tool), &reply.envelope, Some(&forwarded)).possible_commit
        {
            if self
                .engine
                .revive_session_on_driver(self.driver, &self.session, self.deadline)
                .await
            {
                self.session_revived
                    .store(true, std::sync::atomic::Ordering::Release);
                reply = self
                    .driver
                    .call_envelope(tool, forwarded.clone(), self.deadline)
                    .await;
                if self
                    .engine
                    .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
                {
                    return Err(Box::new(fail(
                        "stopped_by_person",
                        "Stopped computer use (Esc).",
                    )));
                }
            } else {
                self.session_dead_unrevived
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
        if let Some(error) = driver_error(&reply.envelope, Some(tool), Some(&forwarded)) {
            return Err(Box::new(error));
        }
        Ok((reply, self.generation))
    }
    fn now_ms(&self) -> i64 {
        now_ms()
    }
    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
}

/// The driver as `app.waitFor` reads it: acquires `engine.inner` only for each individual poll
/// tick, releases `inner` across every sleep interval, and fails fast if `connection_generation`
/// changes (driver recycled or restarted) or if the host pauses/stops/locks mid-wait.
struct UnlockedWaitVia<'a> {
    engine: &'a CuaAppEngine,
    thread: &'a ThreadId,
    target_pid: Option<u32>,
    initial_generation: u64,
    deadline: tokio::time::Instant,
}

#[async_trait]
impl super::desktop::wait::WaitDriver for UnlockedWaitVia<'_> {
    async fn request(&self, tool: &str, args: Value) -> Result<Value, Box<ScreenRunError>> {
        if self.engine.is_emergency_stopped() {
            return Err(Box::new(fail(
                "stopped_by_person",
                "Stopped computer use (Esc).",
            )));
        }
        if self.engine.is_session_locked() {
            return Err(Box::new(fail("screen_locked", "The screen is locked.")));
        }
        if self.engine.pause().is_paused() {
            return Err(Box::new(fail(
                "screen_paused",
                "Paused, you used the screen.",
            )));
        }
        if self
            .engine
            .live_control_state
            .is_thread_or_pid_controlled(self.thread, self.target_pid)
        {
            return Err(Box::new(fail(
                "user_in_control",
                "The person is currently controlling this app from live view.",
            )));
        }
        let session = host_cursor_session_for_generation(self.initial_generation);
        let forwarded = if tool == "list_windows" {
            args
        } else {
            with_cursor_session_for(args, &session)
        };
        let Ok(mut inner) = tokio::time::timeout_at(self.deadline, self.engine.inner.lock()).await
        else {
            return Err(Box::new(fail(
                "deadline",
                "waitFor timed out waiting for engine lock.",
            )));
        };
        if self
            .engine
            .live_control_state
            .is_thread_or_pid_controlled(self.thread, self.target_pid)
        {
            return Err(Box::new(fail(
                "user_in_control",
                "The person is currently controlling this app from live view.",
            )));
        }
        if inner.generation != self.initial_generation || inner.timeout_suspect {
            return Err(Box::new(fail(
                "unavailable",
                "The computer use driver connection recycled during waitFor; observe again.",
            )));
        }
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Box::new(fail(
                "unavailable",
                "The computer use driver stopped during waitFor.",
            )));
        };
        if driver.is_connection_lost() {
            self.engine.handle_driver_drop_locked(&mut inner).await;
            return Err(Box::new(fail(
                "unavailable",
                "The computer use driver connection was lost during waitFor.",
            )));
        }
        let mut reply = driver
            .call_envelope(tool, forwarded.clone(), self.deadline)
            .await;
        let mut person_stopped = self
            .engine
            .dispatch_embedded_daemon_signals(&inner, &reply.envelope);
        CuaAppEngine::record_driver_call_outcome(&mut inner, &reply.envelope);
        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.engine.handle_driver_drop_locked(&mut inner).await;
        } else if !person_stopped
            && self
                .engine
                .recover_dead_session_locked(
                    &mut inner,
                    &reply.envelope,
                    Some(self.thread),
                    self.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            reply = live_driver
                .call_envelope(tool, forwarded.clone(), self.deadline)
                .await;
            person_stopped = self
                .engine
                .dispatch_embedded_daemon_signals(&inner, &reply.envelope);
            CuaAppEngine::record_driver_call_outcome(&mut inner, &reply.envelope);
            if is_driver_connection_lost(&reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.engine.handle_driver_drop_locked(&mut inner).await;
            }
        }
        drop(inner);
        if person_stopped {
            return Err(Box::new(fail(
                "stopped_by_person",
                "Stopped computer use (Esc).",
            )));
        }
        if let Some(error) = driver_error(&reply.envelope, Some(tool), Some(&forwarded)) {
            return Err(Box::new(error));
        }
        Ok(reply.envelope)
    }
    fn now_ms(&self) -> i64 {
        now_ms()
    }
    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
}

/// The driver as bounded window-settle observation reads it.
struct SettleVia<'a> {
    engine: &'a CuaAppEngine,
    driver: &'a CuaDriver,
}

#[async_trait]
impl SettleProbe for SettleVia<'_> {
    async fn try_native_settle(
        &self,
        _pid: u64,
        _window_id: u64,
        _quiet_ms: u64,
        _timeout_ms: u64,
        _deadline_ms: i64,
    ) -> Option<Result<Value, Box<ScreenRunError>>> {
        None
    }

    async fn list_windows(&self, pid: u64, deadline_ms: i64) -> Result<Value, Box<ScreenRunError>> {
        let args = json!({"pid": pid});
        let reply = self
            .driver
            .call_envelope("list_windows", args.clone(), instant_of(deadline_ms))
            .await;
        if self
            .engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
        {
            return Err(Box::new(fail(
                "stopped_by_person",
                "Stopped computer use (Esc).",
            )));
        }
        if let Some(error) = driver_error(&reply.envelope, Some("list_windows"), Some(&args)) {
            return Err(Box::new(error));
        }
        Ok(driver_value(&reply.envelope)
            .cloned()
            .unwrap_or(Value::Null))
    }

    fn now_ms(&self) -> i64 {
        now_ms()
    }

    async fn sleep_ms(&self, ms: i64) {
        tokio::time::sleep(Duration::from_millis(ms.max(0) as u64)).await;
    }
}

/// The input tools this engine dispatches (right_click stays right_click).
fn input_tool(method: AppMethod) -> Option<&'static str> {
    Some(match method {
        AppMethod::Click => "click",
        AppMethod::RightClick => "right_click",
        AppMethod::Hover => "move_cursor",
        AppMethod::Scroll => "scroll",
        AppMethod::Drag => "drag",
        AppMethod::TypeText => "type_text",
        AppMethod::PressKey => "press_key",
        AppMethod::SetValue => "set_value",
        AppMethod::BringToFront => "bring_to_front",
        _ => return None,
    })
}

impl CuaAppEngine {
    /// The engine for a host whose data dir is `data_dir`: resolves and re-verifies the helper
    /// dynamically on every use (shared signed helper adoption -> managed atomic install ->
    /// bundled fallback).
    pub async fn for_host(data_dir: &std::path::Path, desk: Arc<dyn ApprovalDesk>) -> Self {
        let busy = super::driver::is_helper_busy();
        let (launch, _) =
            DriverLaunch::resolve_for_host(data_dir, data_dir.join("cua"), busy).await;
        let probe = launch.as_ref().map(|l| DriverLaunch {
            executable: l.executable.clone(),
            state_dir: data_dir.join(super::status::PROBE_DIR),
            helper: l.helper.clone(),
        });
        Self::new_with_data_dir(Some(data_dir.to_path_buf()), launch, probe, desk)
    }

    pub fn new(
        launch: Option<DriverLaunch>,
        probe: Option<DriverLaunch>,
        desk: Arc<dyn ApprovalDesk>,
    ) -> Self {
        Self::new_with_data_dir(None, launch, probe, desk)
    }

    fn new_with_data_dir(
        data_dir: Option<std::path::PathBuf>,
        launch: Option<DriverLaunch>,
        probe: Option<DriverLaunch>,
        desk: Arc<dyn ApprovalDesk>,
    ) -> Self {
        // When running through a macOS helper (or resolving dynamically via `data_dir`), Input
        // Monitoring belongs to the helper process, never the host process. Default fail-safe to
        // `false` until the helper's grant probe confirms `input_monitoring == Some(true)`.
        let uses_helper = data_dir.is_some()
            || launch.as_ref().is_some_and(|l| l.helper.is_some())
            || probe.as_ref().is_some_and(|l| l.helper.is_some());
        let initial_escape_tap = if uses_helper {
            false
        } else {
            Self::host_escape_tap_available()
        };
        let live_frames_signal = super::live_frames::LiveStateSignal::new();
        let live_control_state =
            super::live_control::DesktopLiveControlState::new(live_frames_signal.clone());
        desk.set_live_frames_signal(live_frames_signal.clone());
        Self {
            data_dir,
            launch,
            probe,
            desk,
            inner: Arc::new(tokio::sync::Mutex::new(Inner {
                driver: None,
                generation: 0,
                admitted: BTreeSet::new(),
                cursor_synced: None,
                pending_approvals: HashSet::new(),
                unconfirmed_stop_fence: false,
                timeout_suspect: false,
                session_recycle_pending: false,
                answered_calls_in_generation: 0,
                zero_rt_consecutive_crashes: 0,
                crash_loop_cooldown_until: None,
                respawn_timestamps: VecDeque::new(),
                last_ended_turn_rank: HashMap::new(),
                unconfirmed_stops: Vec::new(),
                approvals: AppApprovals::default(),
                person_runs: HashMap::new(),
                leases: AppLeases::default(),
                monitor: None,
                resume_cards: Vec::new(),
                bindings: HashMap::new(),
                bound: HashMap::new(),
                foreground_ended: HashSet::new(),
                last_driver_resolve_ms: None,
                stale_targets: HashMap::new(),
                cell_trackers: HashMap::new(),
                bound_windows_cache: HashMap::new(),
                last_apps_list: None,
                preflighted_browser_groups: HashSet::new(),
                observations: HashMap::new(),
                epoch: 0,
            })),
            ready: Arc::new(std::sync::Mutex::new(None)),
            active_kill: Arc::new(std::sync::Mutex::new(None)),
            capture_cancel_dirty: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            driver_secure_input_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(test)]
            secure_input_override: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(test)]
            shutdown_timeout_override: std::sync::RwLock::new(None),
            #[cfg(test)]
            crash_loop_cooldown_override: std::sync::RwLock::new(None),
            #[cfg(test)]
            respawn_cap_override: std::sync::RwLock::new(None),
            #[cfg(test)]
            turn_ended_timeout_override: std::sync::RwLock::new(None),
            #[cfg(test)]
            startup_deadline_trigger: std::sync::RwLock::new(None),
            transport_override: std::sync::RwLock::new(None),
            startup_phase: Arc::new(StartupPhaseTracker::new(DriverStartupPhase::Resolve)),
            cursor_emitter: Arc::new(tokio::sync::Mutex::new(HostCursorEmitter::new())),
            control_observer: Arc::new(std::sync::RwLock::new(None)),
            pause: Arc::default(),
            active_until: Arc::default(),
            session_expiries: Arc::new(std::sync::Mutex::new(HashMap::new())),
            lease_expiries: Arc::new(std::sync::Mutex::new(HashMap::new())),
            activity_expiry_task: Arc::new(std::sync::Mutex::new(None)),
            in_flight_calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            in_flight_threads: Arc::new(std::sync::Mutex::new(HashMap::new())),
            pending_approval_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            embedded_callbacks: Arc::new(std::sync::Mutex::new(None)),
            strict_input_guards_default: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            session_locked: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            escape_tap_available: Arc::new(std::sync::atomic::AtomicBool::new(initial_escape_tap)),
            activity_tx: tokio::sync::watch::channel(CuaActivityState {
                active: false,
                emergency_stopped: false,
                session_locked: false,
                escape_tap_available: initial_escape_tap,
                audit_error: None,
            })
            .0,
            overlay_hide_ack_timeout: std::sync::RwLock::new(Duration::from_millis(250)),
            input_rpc_timeout: std::sync::RwLock::new(DEFAULT_PER_INPUT_RPC_TIMEOUT),
            grants_missing: Default::default(),
            restart_driver: Default::default(),
            unconfirmed_stop_fenced: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            prompted: Default::default(),
            declined: Default::default(),
            guide: std::sync::OnceLock::new(),
            screen_recording_guide_gate: super::permissions::ScreenRecordingGuideGate::new(),
            settings: std::sync::RwLock::new(None),
            enabled_default: std::sync::atomic::AtomicBool::new(true),
            cursor_config: std::sync::RwLock::new(HostCursorConfig::default()),
            cursor_phases: Arc::new(std::sync::RwLock::new(None)),
            active_cursor_targets: Arc::new(std::sync::Mutex::new(HashMap::new())),
            overlay_bridge: Arc::new(std::sync::Mutex::new(NativeOverlayBridge::new())),
            overlay_hub_wired: std::sync::atomic::AtomicBool::new(false),
            live_targets: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_target_bounds: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_approved: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_denied: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_person_runs: Arc::new(std::sync::Mutex::new(HashMap::new())),
            live_frames_signal,
            live_control_state,
        }
    }

    /// Overrides the driver wire transport (primarily for stdio-specific tests or opt-out).
    pub fn with_transport_override(self, transport: DriverTransport) -> Self {
        *self
            .transport_override
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(transport);
        self
    }

    /// Updates or clears the runtime driver transport override.
    pub fn set_transport_override(&self, transport: Option<DriverTransport>) {
        *self
            .transport_override
            .write()
            .unwrap_or_else(|e| e.into_inner()) = transport;
    }

    /// Returns the most recent driver startup phase reached (for timeout diagnostics).
    pub fn last_startup_phase(&self) -> DriverStartupPhase {
        self.startup_phase.get()
    }

    fn effective_transport(&self, launch: &DriverLaunch) -> DriverTransport {
        if launch.helper.is_some() {
            return DriverTransport::McpStdio;
        }
        if let Some(explicit) = *self
            .transport_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
        {
            return explicit;
        }
        if let Ok(raw) = std::env::var(TRANSPORT_ENV) {
            match raw.trim().to_ascii_lowercase().as_str() {
                "mcp_stdio" | "stdio" => return DriverTransport::McpStdio,
                "embedded_daemon" | "daemon" => return DriverTransport::EmbeddedDaemon,
                _ => {}
            }
        }
        launch.default_transport()
    }

    fn crash_loop_cooldown(&self) -> Duration {
        #[cfg(test)]
        if let Some(d) = *self
            .crash_loop_cooldown_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
        {
            return d;
        }
        CRASH_LOOP_COOLDOWN
    }

    fn respawn_cap(&self) -> (usize, Duration) {
        #[cfg(test)]
        if let Some(cap) = *self
            .respawn_cap_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
        {
            return cap;
        }
        (RESPAWN_CAP_MAX, RESPAWN_CAP_WINDOW)
    }

    fn turn_ended_timeout(&self) -> Duration {
        #[cfg(test)]
        if let Some(d) = *self
            .turn_ended_timeout_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
        {
            return d;
        }
        TURN_ENDED_TIMEOUT
    }

    /// Bounds driver startup by the call deadline. Tests may install a trigger instead
    /// (`startup_deadline_trigger`) so they fire the deadline only after the fake driver proved
    /// the phase it reached; outside tests this is exactly `timeout_at(deadline, start)`.
    async fn start_within_deadline<F: std::future::Future>(
        &self,
        deadline: tokio::time::Instant,
        start: F,
    ) -> Result<F::Output, tokio::time::error::Elapsed> {
        #[cfg(test)]
        {
            let trigger = self
                .startup_deadline_trigger
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if let Some(trigger) = trigger {
                return tokio::select! {
                    biased;
                    out = start => Ok(out),
                    () = trigger.notified() => {
                        // The same error type the timer gives, so the caller takes its deadline path.
                        Err(tokio::time::timeout(Duration::ZERO, std::future::pending::<()>())
                            .await
                            .expect_err("a zero timeout on a pending future elapses"))
                    }
                };
            }
        }
        tokio::time::timeout_at(deadline, start).await
    }

    fn startup_timeout_error(phase: DriverStartupPhase) -> AppError {
        let message = match phase {
            DriverStartupPhase::Resolve => {
                "The computer use driver timed out during startup phase: resolve."
            }
            DriverStartupPhase::Spawn => {
                "The computer use driver timed out during startup phase: spawn."
            }
            DriverStartupPhase::EndpointReady => {
                "The computer use driver timed out during startup phase: endpoint_ready."
            }
            DriverStartupPhase::Metadata => {
                "The computer use driver timed out during startup phase: metadata."
            }
            DriverStartupPhase::SessionInit => {
                "The computer use driver timed out during startup phase: session_init."
            }
        };
        not_sent(
            "computer_use_unavailable",
            message,
            "Quit and reopen GOAT 2, then make a new request.",
        )
    }

    fn crash_loop_error() -> AppError {
        not_sent(
            "computer_use_crash_loop",
            "The computer use driver exited repeatedly without answering; recovery is cooling down.",
            "Wait briefly and observe the desktop again.",
        )
    }

    /// Records whether a driver call timed out (`timeout_suspect`) or answered cleanly.
    fn record_driver_call_outcome(inner: &mut Inner, envelope: &Value) {
        if is_driver_call_timed_out(envelope) {
            inner.timeout_suspect = true;
            return;
        }
        if envelope.get("status").and_then(Value::as_str) == Some("settled") {
            inner.answered_calls_in_generation =
                inner.answered_calls_in_generation.saturating_add(1);
            inner.zero_rt_consecutive_crashes = 0;
        }
    }

    fn record_zero_rt_crash(&self, inner: &mut Inner) {
        if inner.answered_calls_in_generation == 0 {
            inner.zero_rt_consecutive_crashes = inner.zero_rt_consecutive_crashes.saturating_add(1);
            if inner.zero_rt_consecutive_crashes >= CRASH_LOOP_THRESHOLD {
                inner.crash_loop_cooldown_until =
                    Some(tokio::time::Instant::now() + self.crash_loop_cooldown());
            }
        }
        inner.answered_calls_in_generation = 0;
    }

    async fn flush_daemon_cursor_forgets(&self, driver: &CuaDriver) {
        let keys = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain_pending_cursor_forgets();
        if keys.is_empty() || driver.transport() != DriverTransport::EmbeddedDaemon {
            return;
        }
        let mut emitter = self.cursor_emitter.lock().await;
        for key in keys {
            let _ = forget_host_cursor(driver, &mut emitter, &key).await;
        }
    }

    fn spawn_daemon_cursor_forgets(&self, keys: Vec<String>) {
        if keys.is_empty() {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let inner = self.inner.clone();
        let emitter = self.cursor_emitter.clone();
        rt.spawn(async move {
            let guard = inner.lock().await;
            let Some(driver) = guard.driver.as_ref() else {
                return;
            };
            if driver.transport() != DriverTransport::EmbeddedDaemon {
                return;
            }
            let mut emitter = emitter.lock().await;
            for key in keys {
                let _ = forget_host_cursor(driver, &mut emitter, &key).await;
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    async fn emit_daemon_pointer_cursor(
        &self,
        driver: &CuaDriver,
        ctx: &AppCallCtx,
        tool: &str,
        forwarded: &Map<String, Value>,
        window_point: Option<(f64, f64)>,
        bound: Option<&BoundWindow>,
        pressed_override: Option<bool>,
    ) {
        if driver.transport() != DriverTransport::EmbeddedDaemon {
            return;
        }
        let config = self.cursor_config();
        let visible = self.current_overlay_suppression().is_none()
            && config.show_agent_cursor
            && config.agent_cursor_enabled;
        let basis = bound.and_then(|b| {
            b.window_bounds
                .or(b.frames_basis)
                .or_else(|| b.latest_screenshot.as_ref().map(|s| s.basis))
        });
        let global_coords = |pt: AgentCursorPoint| -> (f64, f64) {
            if let Some(rect) =
                basis.filter(|r| r.x.is_finite() && r.y.is_finite() && r.w > 0.0 && r.h > 0.0)
            {
                (rect.x + pt.fx * rect.w, rect.y + pt.fy * rect.h)
            } else if let Some((wx, wy)) = window_point {
                (wx, wy)
            } else {
                (pt.fx * 1280.0, pt.fy * 800.0)
            }
        };
        let points = cua_action_points(tool, forwarded, window_point, bound, None);
        let Some((pt, default_acting)) = points.last().copied() else {
            return;
        };
        let (gx, gy) = if let (Some((wx, wy)), Some(rect)) = (
            window_point,
            basis.filter(|r| r.x.is_finite() && r.y.is_finite()),
        ) {
            (rect.x + wx, rect.y + wy)
        } else {
            global_coords(pt)
        };
        let pressed = visible && pressed_override.unwrap_or(default_acting);
        let fallback_target = Self::app_cursor_target(ctx, bound)
            .map(|t| host_cursor_key(&ctx.thread, &t.id))
            .unwrap_or_else(|| {
                let win_id = bound
                    .map(|b| b.window_id)
                    .or_else(|| ctx.binding.map(|b| b.window_id))
                    .unwrap_or(0);
                host_cursor_key(&ctx.thread, &format!("window:{win_id}"))
            });
        let mut emitter = self.cursor_emitter.lock().await;
        let maybe_frame = {
            let bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            bridge.build_active_host_cursor_frame(&mut emitter, &config, gx, gy)
        };
        if let Some(mut frame) = maybe_frame {
            if let Some(explicit_pressed) = pressed_override {
                frame.pressed = frame.visible && explicit_pressed;
            }
            let outcome = driver.send_host_cursor_frame(&frame).await;
            emitter.record_outcome(&frame, outcome);
        } else {
            let _ = emit_host_cursor_frame(
                driver,
                &mut emitter,
                &fallback_target,
                gx,
                gy,
                visible,
                pressed,
            )
            .await;
        }
    }

    /// Deterministically drains held inputs, leases, and cursors when a turn ends (`stop`,
    /// `interrupt`, or `subagent_stop`). Stale `turn_rank` values older than or equal to an
    /// already-ended turn for `session_key` are ignored. If the embedded daemon fails to ack
    /// cleanup within 1500ms, escalates to immediate process-group / Job Object kill.
    pub async fn on_turn_ended(&self, session_key: &str, turn_rank: u64, reason: TurnEndReason) {
        let session_key = session_key.trim();
        if session_key.is_empty() || turn_rank == 0 {
            return;
        }
        let is_subagent = matches!(reason, TurnEndReason::SubagentStop);
        let mut inner = self.inner.lock().await;
        if inner
            .last_ended_turn_rank
            .get(session_key)
            .is_some_and(|prev| turn_rank <= *prev)
        {
            return;
        }
        if inner.last_ended_turn_rank.len() >= 4096 {
            inner.last_ended_turn_rank.clear();
        }
        inner
            .last_ended_turn_rank
            .insert(session_key.to_owned(), turn_rank);

        let thread = ThreadId(session_key.to_owned());
        inner.leases.release_thread(&thread);
        self.hide_thread_cursors(&thread, CursorHideReason::Ended);
        let (overlay_hide, mut pending_forgets) = {
            let mut bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let hide = bridge.unbind_thread(&thread);
            let forgets = bridge.drain_pending_cursor_forgets();
            (hide, forgets)
        };
        if let Some(cmd) = overlay_hide {
            self.send_active_overlay(cmd);
        }
        if !is_subagent {
            inner.drop_thread_targets(&thread, "turn_ended");
            self.activity_handle().clear_thread(&thread);
            self.live_control_state.revoke_thread(&thread);
        }

        let Some(driver) = inner.driver.as_ref() else {
            return;
        };
        if driver.transport() != DriverTransport::EmbeddedDaemon {
            return;
        }

        let turn_id = format!("turn-{turn_rank}");
        let timeout = self.turn_ended_timeout();
        let outcome = driver
            .send_turn_ended(session_key, &turn_id, reason.into(), timeout)
            .await;
        let drained_cleanly = matches!(
            &outcome,
            Ok(Some(summary))
                if summary.idempotent_replay
                    || (summary.handles_closed && summary.cursor_parked)
        );
        if !drained_cleanly {
            tracing::warn!(
                target: "goat2_host::cua::engine",
                session_key,
                turn_rank,
                reason = ?reason,
                outcome = ?outcome,
                "embedded daemon turn_ended was unacked or timed out; escalating to forced process kill"
            );
            if let Some(mut kill) = self
                .active_kill
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                kill.kill_now();
            }
            self.handle_driver_drop_locked(&mut inner).await;
            return;
        }

        let prefix = format!("{session_key}:");
        let mut emitter = self.cursor_emitter.lock().await;
        for tracked in emitter.tracked_keys() {
            if tracked.starts_with(&prefix) && !pending_forgets.contains(&tracked) {
                pending_forgets.push(tracked);
            }
        }
        for key in pending_forgets {
            let _ = forget_host_cursor(driver, &mut emitter, &key).await;
        }
    }

    fn uses_helper(&self) -> bool {
        self.data_dir.is_some()
            || self.launch.as_ref().is_some_and(|l| l.helper.is_some())
            || self.probe.as_ref().is_some_and(|l| l.helper.is_some())
    }

    /// Whether the host itself has a live global Input Monitoring / physical Esc hook.
    /// On macOS this queries `CGPreflightListenEventAccess`; on non-macOS hosts it reflects
    /// actual hook capability (`false` unless a cross-OS Esc hook reports availability) instead
    /// of blindly returning `true` (`WL-106`/`WL-207`).
    pub fn host_escape_tap_available() -> bool {
        #[cfg(target_os = "macos")]
        {
            super::permissions::input_monitoring_granted()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn has_configured_driver(&self) -> bool {
        self.data_dir.is_some() || self.launch.is_some() || self.probe.is_some()
    }

    /// Configures strict input guards (paste block, chat send guard, table-cell edit guard).
    /// Defaults to `true` (`DF-411`).
    pub fn set_strict_input_guards(&self, strict: bool) {
        self.strict_input_guards_default
            .store(strict, std::sync::atomic::Ordering::SeqCst);
    }

    /// Current strict-input-guards policy applied onto bound windows before every input (`DF-411`).
    pub fn strict_input_guards(&self) -> bool {
        if let Some(rx) = self
            .settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return rx.borrow().cua_strict_input_guards;
        }
        self.strict_input_guards_default
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Per-input driver RPC deadline cap (default 12s, C1).
    pub fn input_rpc_timeout(&self) -> Duration {
        *self
            .input_rpc_timeout
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn set_input_rpc_timeout_for_test(&self, timeout: Duration) {
        *self
            .input_rpc_timeout
            .write()
            .unwrap_or_else(|e| e.into_inner()) = timeout;
    }

    /// Computes the per-input driver RPC deadline, capping `ctx_deadline` at
    /// `now + input_rpc_timeout` (plus any explicit `duration_ms` key-hold time) (C1).
    pub(crate) fn capped_input_rpc_deadline(
        &self,
        now: tokio::time::Instant,
        ctx_deadline: tokio::time::Instant,
        forwarded: &Value,
    ) -> tokio::time::Instant {
        let mut cap = self.input_rpc_timeout();
        if let Some(hold_ms) = forwarded
            .get("duration_ms")
            .and_then(Value::as_u64)
            .filter(|ms| *ms > 0)
        {
            cap = cap.saturating_add(Duration::from_millis(hold_ms));
        }
        if let Some(steps) = forwarded.get("steps").and_then(Value::as_array) {
            let total_hold_ms: u64 = steps
                .iter()
                .filter_map(|step| {
                    step.get("args")
                        .and_then(|a| a.get("duration_ms"))
                        .and_then(Value::as_u64)
                })
                .fold(0u64, u64::saturating_add);
            if total_hold_ms > 0 {
                cap = cap.saturating_add(Duration::from_millis(total_hold_ms));
            }
        }
        now.checked_add(cap)
            .map_or(ctx_deadline, |d| ctx_deadline.min(d))
    }

    /// Updates whether the active helper/host has Input Monitoring for physical Esc emergency stop.
    /// Transitioning `false -> true` flags a clean driver restart/rebind so the helper/driver
    /// picks up the newly granted tap (`DF-705`).
    pub fn update_escape_tap_available(&self, available: bool) {
        let prev = self
            .escape_tap_available
            .swap(available, std::sync::atomic::Ordering::SeqCst);
        if !prev && available {
            self.restart_driver
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.invalidate_readiness();
        }
        self.publish_activity();
    }

    /// Builds the `on_emergency_stop` and `on_human_input` callbacks shared by `McpStdio` helper
    /// channels and `EmbeddedDaemon` transport paths (`DF-705`, `WL-106`/`WL-207`).
    fn build_driver_callbacks(&self) -> DriverCallbacks {
        let stop_handle = self.stop_handle();
        let in_flight_calls = self.in_flight_calls.clone();
        let pending_approval_count = self.pending_approval_count.clone();
        let activity_estop = self.activity_handle();
        let on_emergency_stop: super::driver::EmergencyStopCallback =
            Arc::new(move |reason: String| {
                let in_flight = in_flight_calls.load(std::sync::atomic::Ordering::Acquire) > 0;
                let (has_session, within_lease) = activity_estop.has_live_session_or_lease();
                let has_pending_approval =
                    pending_approval_count.load(std::sync::atomic::Ordering::Acquire) > 0;
                if !in_flight && !within_lease && !has_session && !has_pending_approval {
                    tracing::debug!(
                        target: "goat2_host::cua::engine",
                        reason = %reason,
                        "ignoring helper/daemon personStop while computer use is idle"
                    );
                    return;
                }
                let (_now, normalized, newly_stopped, inflight_threads) =
                    stop_handle.trigger_emergency_stop_now(&reason);
                let cleanup = stop_handle.clone();
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(async move {
                        let halted = {
                            let mut locked = cleanup.inner.lock().await;
                            cleanup
                                .finish_cleanup_locked(&mut locked, inflight_threads)
                                .await
                        };
                        if newly_stopped {
                            cleanup
                                .record_emergency_stop_for(&halted, &normalized)
                                .await;
                        }
                    });
                }
            });
        let pause_hi = self.pause.clone();
        let in_flight_hi = self.in_flight_calls.clone();
        let activity_hi = self.activity_handle();
        let cursor_phases_hi = self.cursor_phases.clone();
        let active_cursor_targets_hi = self.active_cursor_targets.clone();
        let active_kill_hi = self.active_kill.clone();
        let overlay_bridge_hi = self.overlay_bridge.clone();
        let live_frames_signal_hi = self.live_frames_signal.clone();
        let live_control_state_hi = self.live_control_state.clone();
        let on_human_input: super::driver::HumanInputCallback = Arc::new(move |at, kind| {
            let has_live_lease = live_control_state_hi.has_any_lease();
            if !ORDINARY_INPUT_PAUSES && !has_live_lease {
                return;
            }
            let now = now_ms();
            let in_flight = in_flight_hi.load(std::sync::atomic::Ordering::Acquire) > 0;
            let (_, within_lease) = activity_hi.has_live_session_or_lease();
            if !within_lease && !in_flight && !has_live_lease {
                return;
            }
            let paused = {
                let mut pause = pause_hi.lock().unwrap_or_else(|e| e.into_inner());
                let _ = pause.human_input(now, &[(at, kind)]);
                pause.is_paused()
            };
            if paused {
                // Privacy Rule 4: local desktop human input ALWAYS wins over remote live view.
                live_control_state_hi.revoke_all();
                pause_all_cursors_with(
                    &cursor_phases_hi,
                    &active_cursor_targets_hi,
                    CursorHideReason::HumanInput,
                );
                let mut bridge = overlay_bridge_hi.lock().unwrap_or_else(|e| e.into_inner());
                bridge.clear_active_for_suppression();
                hide_active_overlay_with_reason(&active_kill_hi, "human_input");
                live_frames_signal_hi.bump();
            }
        });
        DriverCallbacks {
            on_emergency_stop: Some(on_emergency_stop),
            on_human_input: Some(on_human_input),
        }
    }

    /// Triggers the active `EmbeddedDaemon` emergency-stop callback (or fails closed directly via
    /// `self.stop_handle()` when `self.embedded_callbacks` is `None`), respecting the
    /// active/pending-approval guard. Returns `true` when emergency stop was triggered
    /// (`WL-106`/`WL-207`).
    pub fn trigger_embedded_daemon_emergency_stop(&self, reason: &str) -> bool {
        let in_flight = self
            .in_flight_calls
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        let (has_session, within_lease) = self.activity_handle().has_live_session_or_lease();
        let has_pending_approval = self
            .pending_approval_count
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        if !in_flight && !within_lease && !has_session && !has_pending_approval {
            tracing::debug!(
                target: "goat2_host::cua::engine",
                reason = %reason,
                "ignoring helper/daemon personStop while computer use is idle"
            );
            return false;
        }
        let cb = self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|c| c.on_emergency_stop.clone());
        if let Some(cb) = cb {
            cb(reason.to_owned());
            return true;
        }
        // Fail closed even when `embedded_callbacks` is `None` (e.g., pending approval before
        // driver spawn or after a transport drop): stop directly via `self.stop_handle()`.
        let stop_handle = self.stop_handle();
        let (_now, normalized, newly_stopped, inflight_threads) =
            stop_handle.trigger_emergency_stop_now(reason);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let halted = {
                    let mut locked = stop_handle.inner.lock().await;
                    stop_handle
                        .finish_cleanup_locked(&mut locked, inflight_threads)
                        .await
                };
                if newly_stopped {
                    stop_handle
                        .record_emergency_stop_for(&halted, &normalized)
                        .await;
                }
            });
        }
        true
    }

    /// Reports a human-input event into the active `EmbeddedDaemon` `on_human_input` callback
    /// (or handles it directly when `self.embedded_callbacks` is `None`), returning `true` when
    /// processed (`WL-106`/`WL-207`).
    pub fn report_embedded_daemon_human_input(
        &self,
        at: i64,
        kind: Option<super::input_log::InputKind>,
    ) -> bool {
        let cb = self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|c| c.on_human_input.clone());
        if let Some(cb) = cb {
            cb(at, kind);
            return true;
        }
        let has_live_lease = self.live_control_state.has_any_lease();
        if !ORDINARY_INPUT_PAUSES && !has_live_lease {
            return false;
        }
        let now = now_ms();
        let in_flight = self
            .in_flight_calls
            .load(std::sync::atomic::Ordering::Acquire)
            > 0;
        let (_, within_lease) = self.activity_handle().has_live_session_or_lease();
        if !within_lease && !in_flight && !has_live_lease {
            return false;
        }
        let paused = {
            let mut pause = self.pause.lock().unwrap_or_else(|e| e.into_inner());
            let _ = pause.human_input(now, &[(at, kind)]);
            pause.is_paused()
        };
        if paused {
            self.live_control_state.revoke_all();
            pause_all_cursors_with(
                &self.cursor_phases,
                &self.active_cursor_targets,
                CursorHideReason::HumanInput,
            );
            let mut bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            bridge.clear_active_for_suppression();
            hide_active_overlay_with_reason(&self.active_kill, "human_input");
            self.live_frames_signal.bump();
        }
        true
    }

    /// Inspects an `EmbeddedDaemon` driver reply envelope for embedded safety signals
    /// (`personStop`, `emergency_stopped`, `aborted_by_user`, `humanInput`) and dispatches them.
    /// Returns `true` when a hard stop signal (`personStop` / `emergency_stopped` /
    /// `aborted_by_user`) was present in `structuredContent` (even when `isError` is `false`).
    fn dispatch_embedded_daemon_signals_for_driver(
        &self,
        driver: &CuaDriver,
        envelope: &Value,
    ) -> bool {
        if driver.transport() != DriverTransport::EmbeddedDaemon {
            return false;
        }
        let Some(structured) = envelope
            .get("result")
            .and_then(|r| r.get("structuredContent"))
        else {
            return false;
        };
        let mut stopped = false;
        if let Some(person_stop) = structured
            .get("personStop")
            .filter(|v| !v.is_null() && v.as_bool() != Some(false))
        {
            let reason = person_stop
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(EMERGENCY_STOP_ESC_REASON);
            let _ = self.trigger_embedded_daemon_emergency_stop(reason);
            stopped = true;
        } else if matches!(
            structured
                .get("refusal")
                .and_then(|r| r.get("code"))
                .or_else(|| structured.get("code"))
                .and_then(Value::as_str),
            Some("emergency_stopped" | "aborted_by_user")
        ) {
            let _ = self.trigger_embedded_daemon_emergency_stop(EMERGENCY_STOP_ESC_REASON);
            stopped = true;
        }
        if let Some(hi) = structured.get("humanInput") {
            let at = hi.get("at").and_then(Value::as_i64).unwrap_or_else(now_ms);
            let kind = match hi.get("kind").and_then(Value::as_str) {
                Some("keyboard") => Some(super::input_log::InputKind::Keyboard),
                Some("pointer") => Some(super::input_log::InputKind::Pointer),
                _ => None,
            };
            let _ = self.report_embedded_daemon_human_input(at, kind);
        }
        if let Some(secure_active) = structured
            .get("secureInput")
            .or_else(|| structured.get("secure_input_active"))
            .or_else(|| structured.get("secureField"))
            .and_then(Value::as_bool)
        {
            self.set_helper_secure_input_active(secure_active);
        }
        stopped
    }

    fn dispatch_embedded_daemon_signals(&self, inner: &Inner, envelope: &Value) -> bool {
        inner
            .driver
            .as_ref()
            .is_some_and(|d| self.dispatch_embedded_daemon_signals_for_driver(d, envelope))
    }

    /// Attaches the host-owned agent cursor phase tracker for live cursor snapshot emissions.
    pub fn with_cursor_phases(self, phases: ScreenCursorPhases) -> Self {
        self.set_cursor_phases(phases);
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn record_test_lease(&self, thread: &ThreadId) {
        let mut inner = self.inner.lock().await;
        inner.leases.record_use(
            thread,
            &AppNeed::App {
                pid: 42,
                window_id: 7,
                app: Some("com.apple.TextEdit".into()),
            },
            now_ms(),
        );
    }

    fn activity_handle(&self) -> ActivityHandle {
        ActivityHandle {
            in_flight_calls: self.in_flight_calls.clone(),
            in_flight_threads: self.in_flight_threads.clone(),
            session_expiries: self.session_expiries.clone(),
            lease_expiries: self.lease_expiries.clone(),
            active_until: self.active_until.clone(),
            pause: self.pause.clone(),
            session_locked: self.session_locked.clone(),
            escape_tap_available: self.escape_tap_available.clone(),
            desk: self.desk.clone(),
            activity_tx: self.activity_tx.clone(),
            expiry_task: self.activity_expiry_task.clone(),
            live_frames_signal: self.live_frames_signal.clone(),
        }
    }

    fn publish_activity(&self) {
        self.activity_handle().publish();
    }

    /// Invalidates the cached readiness answer so the next check probes live.
    pub fn invalidate_readiness(&self) {
        *self.ready.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn is_session_locked(&self) -> bool {
        self.session_locked
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Live snapshot of computer-use activity and safety state.
    pub fn cua_activity_state(&self) -> CuaActivityState {
        self.activity_handle().snapshot()
    }

    /// Subscribes to live computer-use activity and safety state transitions.
    pub fn watch_cua_activity(&self) -> tokio::sync::watch::Receiver<CuaActivityState> {
        self.publish_activity();
        self.activity_tx.subscribe()
    }

    /// Handles OS session lock / unlock (or wake / user-did-become-active) transitions.
    /// Always invalidates the readiness cache; on lock halts active sessions gracefully
    /// (`SIGTERM`-first so `HeldJournal` releases modifiers); on unlock never lifts an explicit
    /// human emergency stop and never overwrites helper Input Monitoring with host-process TCC.
    pub async fn on_session_lock(&self, locked: bool, reasons: &[String]) {
        tracing::info!(
            target: "goat2_host::cua::engine",
            locked,
            reasons = ?reasons,
            "computer use session lock transition"
        );
        self.invalidate_readiness();
        self.session_locked
            .store(locked, std::sync::atomic::Ordering::SeqCst);
        if locked {
            self.live_control_state.revoke_all();
            {
                let mut bridge = self
                    .overlay_bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                bridge.clear_active_for_suppression();
                hide_active_overlay_with_reason(&self.active_kill, "screen_locked");
            }
            if let Some(mut kill) = self
                .active_kill
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                kill.kill_now();
            }
            self.pause_all_cursors(CursorHideReason::Ended);
            self.activity_handle().clear_all();
            let mut inner = self.inner.lock().await;
            let released = inner.leases.release_all();
            let now = now_ms();
            {
                let mut pause = self.pause();
                for thread in &released {
                    pause.owner_ended(thread.as_str(), now);
                }
            }
            inner.resume_cards.clear();
            let confirmed = Self::stop_driver_and_monitor(
                &self.active_kill,
                &self.capture_cancel_dirty,
                &self.unconfirmed_stop_fenced,
                self.stop_shutdown_timeout(),
                &mut inner,
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(&mut inner);
            }
            self.activity_handle().clear_all();
        } else {
            if !self.uses_helper() {
                self.escape_tap_available.store(
                    Self::host_escape_tap_available(),
                    std::sync::atomic::Ordering::SeqCst,
                );
            }
            self.publish_activity();
        }
        self.live_frames_signal.bump();
    }

    fn stop_handle(&self) -> EngineStopHandle {
        EngineStopHandle {
            desk: self.desk.clone(),
            inner: self.inner.clone(),
            ready: self.ready.clone(),
            pause: self.pause.clone(),
            in_flight_threads: self.in_flight_threads.clone(),
            pending_approval_count: self.pending_approval_count.clone(),
            embedded_callbacks: self.embedded_callbacks.clone(),
            active_kill: self.active_kill.clone(),
            capture_cancel_dirty: self.capture_cancel_dirty.clone(),
            unconfirmed_stop_fenced: self.unconfirmed_stop_fenced.clone(),
            control_observer: self.control_observer.clone(),
            cursor_phases: self.cursor_phases.clone(),
            active_cursor_targets: self.active_cursor_targets.clone(),
            overlay_bridge: self.overlay_bridge.clone(),
            activity: self.activity_handle(),
            live_frames_signal: self.live_frames_signal.clone(),
            live_control_state: self.live_control_state.clone(),
        }
    }

    /// Attaches both the host-owned agent cursor phase tracker and `CursorHub`'s native overlay
    /// sink so live `CursorPhaseEvent`s (including `overlay_only` toggles) drive the macOS
    /// helper's fd 3 overlay with canonical `AgentCursorOwner`, sequence, and nested `{fx, fy}` point.
    pub fn attach_cursor_hub(
        self: &Arc<Self>,
        hub: &Arc<crate::cursor::CursorHub>,
        phases: ScreenCursorPhases,
    ) {
        self.set_cursor_phases(phases);
        self.overlay_hub_wired
            .store(true, std::sync::atomic::Ordering::Release);
        let weak = Arc::downgrade(self);
        hub.set_native_overlay_sink(move |event| {
            if let Some(engine) = weak.upgrade() {
                engine.handle_cursor_phase_event(event);
            }
        });
    }

    /// Attaches the host-owned agent cursor phase tracker for live cursor snapshot emissions.
    pub fn set_cursor_phases(&self, phases: ScreenCursorPhases) {
        *self
            .cursor_phases
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(phases);
    }

    fn current_overlay_suppression(&self) -> Option<OverlaySuppression> {
        if self.is_emergency_stopped() {
            Some(OverlaySuppression::EmergencyStopped)
        } else if self.is_session_locked() {
            Some(OverlaySuppression::ScreenLocked)
        } else if self.pause().is_paused() {
            Some(OverlaySuppression::HumanInputPaused)
        } else if self.is_stop_fenced() {
            Some(OverlaySuppression::StopUnconfirmed)
        } else if self
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire)
        {
            Some(OverlaySuppression::CaptureCancelled)
        } else if self.is_secure_input_active() {
            Some(OverlaySuppression::SecureInput)
        } else {
            None
        }
    }

    fn send_active_overlay(&self, cmd: Value) {
        if let Some(kill) = self
            .active_kill
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            kill.send_overlay_command(cmd);
        }
    }

    fn overlay_cursor_label(&self, thread: &ThreadId, app: &str) -> String {
        self.desk
            .thread_label(thread)
            .map(|label| label.trim().to_owned())
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| overlay_app_label(app))
    }

    fn bind_overlay_target(
        &self,
        ctx: &AppCallCtx,
        window_id: u64,
        pid: u64,
        app: &str,
        bound: Option<&BoundWindow>,
    ) -> String {
        let binding = OverlayTargetBinding {
            window_id,
            pid,
            app: app.to_owned(),
            cursor_label: self.overlay_cursor_label(&ctx.thread, app),
        };
        let canonical = Self::app_cursor_target(ctx, bound)
            .map(|t| t.id)
            .unwrap_or_else(|| format!("window:{window_id}"));
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        bridge.bind_target(ctx.thread.clone(), canonical.clone(), binding.clone());
        let win_key = format!("window:{window_id}");
        if win_key != canonical {
            bridge.bind_target(ctx.thread.clone(), win_key, binding.clone());
        }
        if let Some(b) = bound
            && !b.target_id.is_empty()
            && b.target_id != canonical
        {
            bridge.bind_target(ctx.thread.clone(), b.target_id.clone(), binding);
        }
        canonical
    }

    /// Translates a host `CursorPhaseEvent` into a native fd 3 helper overlay command when the
    /// target belongs to a bound desktop window. Holds `overlay_bridge` across live settings read
    /// and fd 3 enqueue so no concurrent settings disable or capture hide can race with it.
    pub fn handle_cursor_phase_event(&self, event: &CursorPhaseEvent) {
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let suppressed = self.current_overlay_suppression();
        if suppressed.is_some()
            && !matches!(
                event.snapshot.phase,
                AgentCursorPhase::Hidden | AgentCursorPhase::Yielded
            )
        {
            return;
        }
        let cfg = self.cursor_config();
        if let Some(cmd) = bridge.on_cursor_event(event, &cfg) {
            self.send_active_overlay(cmd);
        }
    }

    /// Re-evaluates the active native fd 3 overlay after a host cursor setting or badge change.
    /// Holds `overlay_bridge` across live settings read and fd 3 enqueue so a redraw can never
    /// overtake a capture hide or use stale settings.
    fn sync_overlay_settings(&self) {
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.current_overlay_suppression().is_some() {
            return;
        }
        let cfg = self.cursor_config();
        if let Some(cmd) = bridge.on_settings_changed(&cfg) {
            self.send_active_overlay(cmd);
        }
    }

    /// Clears any residual native helper overlay belonging to `run_id` when a run finishes
    /// (covering bind-only, launch-only, and post-screenshot targets without an active phase).
    pub fn finish_cursor_run(&self, run_id: &str) {
        let (cmd, forgets) = {
            let mut bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let cmd = bridge.unbind_run(run_id);
            let forgets = bridge.drain_pending_cursor_forgets();
            (cmd, forgets)
        };
        if let Some(cmd) = cmd {
            self.send_active_overlay(cmd);
        }
        self.spawn_daemon_cursor_forgets(forgets);
    }

    fn cursor_phases(&self) -> Option<ScreenCursorPhases> {
        self.cursor_phases
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn app_cursor_target(ctx: &AppCallCtx, bound: Option<&BoundWindow>) -> Option<ScreenTargetRef> {
        let id = ctx
            .target_ref
            .as_ref()
            .and_then(|r| r.get("id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                bound
                    .filter(|b| !b.target_id.is_empty())
                    .map(|b| b.target_id.clone())
            })
            .or_else(|| ctx.binding.map(|b| format!("window:{}", b.window_id)))?;
        let environment_id = ctx
            .target_ref
            .as_ref()
            .and_then(|r| r.get("environmentId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(ctx.thread.as_str())
            .to_owned();
        let generation = ctx
            .target_ref
            .as_ref()
            .and_then(|r| r.get("generation"))
            .and_then(Value::as_u64)
            .or_else(|| bound.map(|b| b.epoch))
            .unwrap_or(1)
            .max(1);
        Some(ScreenTargetRef {
            thread_id: ctx.thread.clone(),
            id,
            kind: ScreenTargetKind::App,
            environment_id,
            run_id: ctx.run_id.as_str().to_owned(),
            turn_id: ctx.turn_id.clone(),
            generation,
        })
    }

    fn remember_cursor_target(&self, target: &ScreenTargetRef) {
        self.active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                (target.thread_id.clone(), target.id.clone()),
                target.clone(),
            );
    }

    fn hide_cursor_target(&self, target: &ScreenTargetRef, reason: CursorHideReason) {
        self.active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(target.thread_id.clone(), target.id.clone()));
        if let Some(phases) = self.cursor_phases() {
            phases.ended(target, reason);
        }
    }

    fn hide_cursor_target_by_key(&self, key: &(ThreadId, String), reason: CursorHideReason) {
        let target = self
            .active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        if let (Some(target), Some(phases)) = (target, self.cursor_phases()) {
            phases.ended(&target, reason);
        }
    }

    fn pause_cursor_target_by_key(&self, key: &(ThreadId, String), reason: CursorHideReason) {
        let target = self
            .active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        if let (Some(target), Some(phases)) = (target, self.cursor_phases()) {
            phases.paused(&target, reason);
        }
    }

    fn hide_thread_cursors(&self, thread: &ThreadId, reason: CursorHideReason) {
        let targets = self.take_thread_cursor_targets(thread);
        if let Some(phases) = self.cursor_phases() {
            for target in &targets {
                phases.ended(target, reason);
            }
        }
    }

    fn pause_thread_cursors(&self, thread: &ThreadId, reason: CursorHideReason) {
        let targets = self.take_thread_cursor_targets(thread);
        if let Some(phases) = self.cursor_phases() {
            for target in &targets {
                phases.paused(target, reason);
            }
        }
    }

    fn take_thread_cursor_targets(&self, thread: &ThreadId) -> Vec<ScreenTargetRef> {
        let mut active = self
            .active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let keys: Vec<_> = active
            .keys()
            .filter(|(t, _)| t == thread)
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|key| active.remove(&key))
            .collect()
    }

    fn hide_all_cursors(&self, reason: CursorHideReason) {
        let targets: Vec<ScreenTargetRef> = self
            .active_cursor_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, target)| target)
            .collect();
        if let Some(phases) = self.cursor_phases() {
            for target in &targets {
                phases.ended(target, reason);
            }
        }
    }

    fn pause_all_cursors(&self, reason: CursorHideReason) {
        pause_all_cursors_with(&self.cursor_phases, &self.active_cursor_targets, reason);
    }

    fn emit_cua_pointer(
        &self,
        ctx: &AppCallCtx,
        tool: &str,
        forwarded: &Map<String, Value>,
        window_point: Option<(f64, f64)>,
        bound: Option<&BoundWindow>,
    ) {
        let Some(phases) = self.cursor_phases() else {
            return;
        };
        let Some(target) = Self::app_cursor_target(ctx, bound) else {
            return;
        };
        let last_point = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_point_for(&ctx.thread, &target.id);
        for (point, acting) in cua_action_points(tool, forwarded, window_point, bound, last_point) {
            phases.pointed(&target, point, acting);
        }
    }

    /// Attaches a live observer invoked whenever emergency-stop state changes.
    pub fn set_control_state_observer(&self, observer: ControlStateObserver) {
        *self
            .control_observer
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(observer);
    }

    /// Current host-wide computer-use emergency stop control state.
    pub fn control_state(&self) -> goat2_contracts::ComputerUseControlState {
        match self.emergency_stop_state() {
            Some(stopped) => goat2_contracts::ComputerUseControlState {
                emergency_stopped: true,
                reason: Some(stopped.reason),
                stopped_at: Some(stopped.stopped_at.max(0) as u64),
            },
            None => goat2_contracts::ComputerUseControlState::default(),
        }
    }

    /// Resolves the current launch target: for a real host (`data_dir.is_some()`), re-runs
    /// signature/driver/protocol verification on every use so user-writable helper bundles can
    /// never be swapped or go stale after host boot.
    async fn resolve_launch(&self, busy: bool) -> Option<DriverLaunch> {
        self.resolve_launch_with_diagnostic(busy).await.0
    }

    /// Resolves the current launch target and any diagnostic reason explaining why resolution
    /// failed.
    async fn resolve_launch_with_diagnostic(
        &self,
        busy: bool,
    ) -> (Option<DriverLaunch>, Option<String>) {
        if let Some(data_dir) = &self.data_dir {
            DriverLaunch::resolve_for_host(data_dir, data_dir.join("cua"), busy).await
        } else {
            (self.launch.clone(), None)
        }
    }

    /// Formats the `computer_use_driver_missing` error with an honest diagnostic when the host
    /// executable runs outside a GOAT 2 `.app` bundle (for example a standalone or service binary
    /// such as `~/.local/bin/goat2-host`).
    pub(crate) fn missing_driver_error(
        host_exe: Option<&std::path::Path>,
        diagnostic_reason: Option<&str>,
        has_data_dir: bool,
    ) -> AppError {
        if let Some(reason) = diagnostic_reason.map(str::trim).filter(|s| !s.is_empty()) {
            tracing::warn!(
                target: "goat2_host::cua::engine",
                diagnostic_reason = reason,
                "computer use driver resolution failed"
            );
        }
        if has_data_dir
            && host_exe.is_some_and(|exe| super::driver::enclosing_bundle(exe).is_none())
        {
            return not_sent(
                "computer_use_driver_missing",
                "goat2-host is running outside a GOAT 2 app bundle, so no bundled Computer Use helper or driver is available.",
                "Launch the bundled GOAT 2 app (or stop the standalone/service goat2-host so GOAT 2 starts its bundled host), or configure GOAT2_CUA_HELPER / GOAT2_CUA_DRIVER.",
            );
        }
        not_sent(
            "computer_use_driver_missing",
            "This build has no computer use driver.",
            "Install a GOAT 2 build that includes computer use.",
        )
    }

    /// Resolves the probe launch target dynamically for real hosts.
    async fn resolve_probe(&self) -> (Option<DriverLaunch>, Option<String>) {
        if let Some(data_dir) = &self.data_dir {
            super::status::resolve_launch_for(data_dir, super::driver::is_helper_busy()).await
        } else {
            (self.probe.clone(), None)
        }
    }

    /// Attach the host's live settings watch so toggling `computerUseEnabled` or cursor settings
    /// takes effect immediately, shutting down any running driver when disabled and pushing updated
    /// cursor settings to an active driver.
    pub fn attach_settings(
        self: &Arc<Self>,
        rx: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    ) {
        {
            let initial = rx.borrow().clone();
            self.set_strict_input_guards(initial.cua_strict_input_guards);
            self.cursor_config
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .apply_host_settings(&initial);
        }
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = Some(rx.clone());
        let weak = Arc::downgrade(self);
        let mut watch_rx = rx;
        tokio::spawn(async move {
            let mut was_enabled = watch_rx.borrow().computer_use_enabled;
            if !was_enabled && let Some(engine) = weak.upgrade() {
                engine.stop_for_disabled().await;
            }
            while watch_rx.changed().await.is_ok() {
                let next = watch_rx.borrow_and_update().clone();
                let now_enabled = next.computer_use_enabled;
                let Some(engine) = weak.upgrade() else {
                    break;
                };
                engine.set_strict_input_guards(next.cua_strict_input_guards);
                let cursor_changed = {
                    let mut cfg = engine
                        .cursor_config
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    let before = cfg.clone();
                    cfg.apply_host_settings(&next);
                    *cfg != before
                };
                if was_enabled && !now_enabled {
                    engine.stop_for_disabled().await;
                } else if !was_enabled && now_enabled {
                    *engine.ready.lock().expect("ready cache") = None;
                }
                if was_enabled != now_enabled {
                    engine.live_frames_signal.bump();
                }
                if now_enabled && cursor_changed {
                    engine.sync_overlay_settings();
                    let _ = engine.sync_cursor_if_running().await;
                }
                was_enabled = now_enabled;
            }
        });
    }

    /// Current host-owned cursor configuration (with host-pinned theme and motion).
    pub fn cursor_config(&self) -> HostCursorConfig {
        let mut cfg = self
            .cursor_config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(rx) = self
            .settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            cfg.apply_host_settings(&rx.borrow());
        }
        if let Some(phases) = self.cursor_phases() {
            cfg.agent_cursor_enabled = phases.native_overlay_enabled();
        }
        cfg
    }

    /// Updates the agent-requested cursor visibility within the host's `showAgentCursor` ceiling.
    /// Agents can never override the host-pinned cursor theme or motion policy.
    pub async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
        let resolved = self
            .cursor_phases()
            .map_or(enabled, |phases| phases.native_overlay_enabled());
        {
            let mut cfg = self
                .cursor_config
                .write()
                .unwrap_or_else(|e| e.into_inner());
            cfg.agent_cursor_enabled = resolved;
        }
        self.sync_overlay_settings();
        let synced = self.sync_cursor_if_running().await;
        synced && self.cursor_config().effective_enabled()
    }

    /// Updates the cross-OS helper/driver-reported secure-input signal (essential on Windows/Linux
    /// where macOS `IsSecureEventInputEnabled()` is unavailable, and additive on macOS).
    pub fn set_helper_secure_input_active(&self, active: bool) {
        let prev = self
            .driver_secure_input_active
            .swap(active, std::sync::atomic::Ordering::SeqCst);
        if prev != active {
            if active {
                self.suppress_overlay_for_privacy("secure_input");
            }
            self.live_frames_signal.bump();
        }
    }

    fn is_secure_input_active(&self) -> bool {
        #[cfg(test)]
        if self
            .secure_input_override
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return true;
        }
        self.driver_secure_input_active
            .load(std::sync::atomic::Ordering::Acquire)
            || secure_input_active()
    }

    /// The secure input check as a shareable probe for drop guards that outlive this borrow.
    fn secure_input_probe(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let driver_flag = self.driver_secure_input_active.clone();
        #[cfg(test)]
        {
            let flag = self.secure_input_override.clone();
            Arc::new(move || {
                flag.load(std::sync::atomic::Ordering::Acquire)
                    || driver_flag.load(std::sync::atomic::Ordering::Acquire)
                    || secure_input_active()
            })
        }
        #[cfg(not(test))]
        {
            Arc::new(move || {
                driver_flag.load(std::sync::atomic::Ordering::Acquire) || secure_input_active()
            })
        }
    }

    fn start_secure_watch(&self) -> SecureWatch {
        let driver_flag = self.driver_secure_input_active.clone();
        #[cfg(test)]
        {
            let flag = self.secure_input_override.clone();
            SecureWatch::start_with(move || {
                flag.load(std::sync::atomic::Ordering::Acquire)
                    || driver_flag.load(std::sync::atomic::Ordering::Acquire)
                    || secure_input_active()
            })
        }
        #[cfg(not(test))]
        {
            SecureWatch::start_with(move || {
                driver_flag.load(std::sync::atomic::Ordering::Acquire) || secure_input_active()
            })
        }
    }

    /// Builds the native overlay `show` command JSON when either `showAgentCursor` (with agent
    /// toggle enabled) or `cursorWindowBorder` is on and no overlay suppression applies.
    #[allow(dead_code)]
    fn build_overlay_show_command(
        &self,
        window_id: u64,
        pid: u64,
        app: &str,
        phase: &'static str,
        tool: Option<&str>,
    ) -> Option<Value> {
        self.build_overlay_show_command_with_point(window_id, pid, app, phase, tool, None, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_overlay_show_command_with_point(
        &self,
        window_id: u64,
        pid: u64,
        app: &str,
        phase: &'static str,
        tool: Option<&str>,
        point: Option<AgentCursorPoint>,
        cursor_label: Option<&str>,
    ) -> Option<Value> {
        if self.current_overlay_suppression().is_some() {
            return None;
        }
        let cursor_cfg = self.cursor_config();
        let binding = OverlayTargetBinding {
            window_id,
            pid,
            app: app.to_owned(),
            cursor_label: cursor_label
                .map(str::to_owned)
                .unwrap_or_else(|| overlay_app_label(app)),
        };
        let phase_enum = match phase {
            "moving" => AgentCursorPhase::Moving,
            "acting" => AgentCursorPhase::Acting,
            "thinking" => AgentCursorPhase::Thinking,
            "resting" => AgentCursorPhase::Resting,
            "yielded" => AgentCursorPhase::Yielded,
            "hidden" => AgentCursorPhase::Hidden,
            _ => AgentCursorPhase::Resting,
        };
        build_show_command(
            &binding,
            None,
            &phase_enum,
            point,
            None,
            tool,
            &cursor_cfg,
            cursor_cfg.agent_cursor_enabled,
            false,
            false,
        )
    }

    /// Shows (or hides when both `showAgentCursor` and `cursorWindowBorder` are disabled) the
    /// native cursor + window border on the helper's fd 3 overlay channel for `window_id` / `pid`.
    #[allow(dead_code)]
    fn show_overlay_for(
        &self,
        driver: &CuaDriver,
        window_id: u64,
        pid: u64,
        app: &str,
        phase: &'static str,
        tool: Option<&str>,
    ) {
        self.show_overlay_for_with_point(
            driver, None, None, window_id, pid, app, phase, tool, None, None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn show_overlay_for_with_point(
        &self,
        driver: &CuaDriver,
        thread_id: Option<&ThreadId>,
        run_id: Option<&str>,
        window_id: u64,
        pid: u64,
        app: &str,
        phase: &'static str,
        tool: Option<&str>,
        point: Option<AgentCursorPoint>,
        cursor_label: Option<&str>,
    ) {
        let binding = OverlayTargetBinding {
            window_id,
            pid,
            app: app.to_owned(),
            cursor_label: cursor_label
                .map(str::to_owned)
                .unwrap_or_else(|| overlay_app_label(app)),
        };
        let phase_enum = match phase {
            "moving" => AgentCursorPhase::Moving,
            "acting" => AgentCursorPhase::Acting,
            "thinking" => AgentCursorPhase::Thinking,
            "resting" => AgentCursorPhase::Resting,
            "yielded" => AgentCursorPhase::Yielded,
            "hidden" => AgentCursorPhase::Hidden,
            _ => AgentCursorPhase::Resting,
        };
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(sup) = self.current_overlay_suppression() {
            match sup {
                OverlaySuppression::EmergencyStopped => {
                    driver.send_overlay(json!({"op": "hide"}));
                }
                other => {
                    driver.send_overlay(json!({"op": "hide", "reason": other.hide_reason()}));
                }
            }
            return;
        }
        let cursor_cfg = self.cursor_config();
        let cmd = bridge.show_direct(
            thread_id,
            run_id,
            binding,
            phase_enum,
            point,
            tool,
            &cursor_cfg,
        );
        if let Some(cmd) = cmd {
            driver.send_overlay(cmd);
        } else if !bridge.is_capturing() && !bridge.has_scoped_active() {
            driver.send_overlay(json!({"op": "hide", "reason": "idle", "overlayOnly": true}));
        }
    }

    /// Clears the bridge's active overlay and hides the helper panel for a privacy refusal
    /// (excluded app, secure input) so no later redraw resurrects it from stale state.
    fn suppress_overlay_for_privacy(&self, reason: &str) {
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        bridge.clear_active_for_suppression();
        hide_active_overlay_with_reason(&self.active_kill, reason);
    }

    /// Why a settled, privacy-allowed capture must still not restore the overlay: a live
    /// suppression, or a pause/stop that came and went while the capture ran.
    fn capture_restore_blocker(&self, safety_generation: u64) -> Option<&'static str> {
        if let Some(sup) = self.current_overlay_suppression() {
            return Some(sup.hide_reason());
        }
        if self.pause().safety_generation() != safety_generation {
            return Some("human_input");
        }
        None
    }

    /// Updates multi-bot and waiting-for-user badge inputs and syncs to an active driver.
    pub async fn update_cursor_badge(&self, active_bots: usize, waiting_for_user: bool) {
        let changed = self.set_cursor_badge_fields(active_bots, waiting_for_user);
        if changed {
            self.sync_overlay_settings();
            let _ = self.sync_cursor_if_running().await;
        }
    }

    fn set_cursor_badge_fields(&self, active_bots: usize, waiting_for_user: bool) -> bool {
        let mut cfg = self
            .cursor_config
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let normalized_bots = active_bots.max(1);
        if cfg.active_bots == normalized_bots && cfg.waiting_for_user == waiting_for_user {
            return false;
        }
        cfg.active_bots = normalized_bots;
        cfg.waiting_for_user = waiting_for_user;
        true
    }

    /// Recomputes live badge inputs from active leases, pending approvals, and human-input pause,
    /// and pushes an update to the currently running driver if the effective config changed.
    async fn refresh_cursor_badge_locked(&self, inner: &mut Inner, deadline: tokio::time::Instant) {
        let active_bots = inner.leases.active_thread_count(now_ms()).max(1);
        let waiting_for_user = self.pause().is_paused() || !inner.pending_approvals.is_empty();
        if !self.set_cursor_badge_fields(active_bots, waiting_for_user) {
            return;
        }
        let desired = self.cursor_config();
        let key = (inner.generation, desired.clone());
        if inner.cursor_synced.as_ref() == Some(&key) {
            return;
        }
        if inner.unconfirmed_stop_fence
            || self
                .capture_cancel_dirty
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        if let Some(driver) = inner.driver.as_ref() {
            let session = host_cursor_session_for_generation(inner.generation);
            let sync_deadline = deadline.min(tokio::time::Instant::now() + Duration::from_secs(3));
            let outcome = sync_driver_cursor_for(
                driver,
                &driver_cursor_config(driver, &desired),
                &session,
                sync_deadline,
            )
            .await;
            if outcome.transport_lost {
                self.handle_driver_drop_locked(inner).await;
            } else if outcome.session_dead {
                let dead_env = json!({
                    "result": {
                        "isError": true,
                        "structuredContent": {"code": "session_ended"}
                    }
                });
                let _ = self
                    .recover_dead_session_locked(inner, &dead_env, None, sync_deadline)
                    .await;
            } else {
                self.sync_overlay_settings();
                if outcome.settled_for_cache() {
                    inner.cursor_synced = Some(key);
                }
            }
        }
    }

    /// Pushes the latest host cursor settings to a currently running driver, if one is active.
    /// Reads `cursor_config()` under `self.inner` so concurrent callers cannot reorder stale state.
    /// Returns `true` when no driver is active or the latest config synced cleanly.
    async fn sync_cursor_if_running(&self) -> bool {
        let Ok(mut inner) = tokio::time::timeout(Duration::from_secs(2), self.inner.lock()).await
        else {
            return false;
        };
        for _ in 0..2 {
            let desired = self.cursor_config();
            let key = (inner.generation, desired.clone());
            if inner.cursor_synced.as_ref() == Some(&key) {
                return true;
            }
            if inner.unconfirmed_stop_fence
                || self
                    .capture_cancel_dirty
                    .load(std::sync::atomic::Ordering::Acquire)
            {
                return false;
            }
            let Some(driver) = inner.driver.as_ref() else {
                return true;
            };
            let session = host_cursor_session_for_generation(inner.generation);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            let outcome = sync_driver_cursor_for(
                driver,
                &driver_cursor_config(driver, &desired),
                &session,
                deadline,
            )
            .await;
            if outcome.transport_lost {
                self.handle_driver_drop_locked(&mut inner).await;
                return false;
            }
            if outcome.session_dead {
                let dead_env = json!({
                    "result": {
                        "isError": true,
                        "structuredContent": {"code": "session_ended"}
                    }
                });
                let recovered = self
                    .recover_dead_session_locked(&mut inner, &dead_env, None, deadline)
                    .await;
                if recovered == SessionRecoveryOutcome::RevivedOnExistingTransport {
                    continue;
                }
                return false;
            }
            if outcome.settled_for_cache() {
                inner.cursor_synced = Some(key);
            } else {
                return false;
            }
            if self.cursor_config() == desired {
                return true;
            }
        }
        inner
            .cursor_synced
            .as_ref()
            .is_some_and(|(_, cfg)| *cfg == self.cursor_config())
    }

    /// Stops any active driver and human-input monitor when Computer Use is disabled.
    async fn stop_for_disabled(&self) {
        self.live_control_state.revoke_all();
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset_for_new_driver();
        self.hide_all_cursors(CursorHideReason::Ended);
        self.invalidate_readiness();
        self.activity_handle().clear_all();
        if let Some(mut kill) = self
            .active_kill
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            kill.kill_now();
        }
        let mut inner = self.inner.lock().await;
        if let Some(driver) = inner.driver.as_ref()
            && driver.transport() == DriverTransport::EmbeddedDaemon
        {
            let mut emitter = self.cursor_emitter.lock().await;
            let _ = forget_all_host_cursors(driver, &mut emitter).await;
        }
        let confirmed = Self::stop_driver_and_monitor(
            &self.active_kill,
            &self.capture_cancel_dirty,
            &self.unconfirmed_stop_fenced,
            self.stop_shutdown_timeout(),
            &mut inner,
        )
        .await;
        if !confirmed {
            self.mark_unconfirmed_stop_locked(&mut inner);
        }
        self.activity_handle().clear_all();
    }

    fn stop_shutdown_timeout(&self) -> Duration {
        #[cfg(test)]
        if let Some(d) = *self
            .shutdown_timeout_override
            .read()
            .unwrap_or_else(|e| e.into_inner())
        {
            return d;
        }
        Duration::from_secs(5)
    }

    /// Cancel-safe driver shutdown: durably installs `unconfirmed_stop_fence` and records
    /// `old.kill_handle()` in `inner.unconfirmed_stops` BEFORE awaiting `old.shutdown()`.
    /// If the awaiting future is cancelled/dropped mid-shutdown, the fence and handle remain
    /// durably armed so no subsequent call can clear `capture_cancel_dirty` or spawn a new
    /// driver without positive termination proof.
    ///
    /// Returns `true` ONLY when `old.shutdown()` positively confirmed exit (`Ok(true)`), no
    /// unconfirmed driver processes remain alive, and no earlier fence was already active.
    async fn shutdown_driver_cancel_safe(
        active_kill: &std::sync::Mutex<Option<DriverKillHandle>>,
        unconfirmed_stop_fenced: &std::sync::atomic::AtomicBool,
        inner: &mut Inner,
        old: CuaDriver,
        timeout: Duration,
    ) -> bool {
        let _ = active_kill.lock().unwrap_or_else(|e| e.into_inner()).take();
        let was_fenced = inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops();
        inner.unconfirmed_stops.push(old.kill_handle());
        inner.unconfirmed_stop_fence = true;
        unconfirmed_stop_fenced.store(true, std::sync::atomic::Ordering::SeqCst);
        old.send_overlay(json!({"op": "hide"}));
        let exited = matches!(
            tokio::time::timeout(timeout, old.shutdown()).await,
            Ok(true)
        );
        let any_alive = inner.retain_alive_unconfirmed_stops();
        if exited && !was_fenced && !any_alive {
            inner.unconfirmed_stop_fence = false;
            unconfirmed_stop_fenced.store(false, std::sync::atomic::Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    /// Returns true if shutdown positively confirmed exit AND no prior unconfirmed stop remains
    /// fenced or alive; returns false when shutdown timed out, cancellation failed, the child
    /// remained alive, or an earlier unconfirmed stop is still fenced.
    async fn stop_driver_and_monitor(
        active_kill: &std::sync::Mutex<Option<DriverKillHandle>>,
        capture_cancel_dirty: &std::sync::atomic::AtomicBool,
        unconfirmed_stop_fenced: &std::sync::atomic::AtomicBool,
        timeout: Duration,
        inner: &mut Inner,
    ) -> bool {
        inner.monitor = None;
        inner.cursor_synced = None;
        for bound in inner.bound.values_mut() {
            retire_driver_reads(bound);
        }
        let confirmed = if let Some(old) = inner.driver.take() {
            Self::shutdown_driver_cancel_safe(
                active_kill,
                unconfirmed_stop_fenced,
                inner,
                old,
                timeout,
            )
            .await
        } else {
            let _ = active_kill.lock().unwrap_or_else(|e| e.into_inner()).take();
            !inner.unconfirmed_stop_fence && !inner.retain_alive_unconfirmed_stops()
        };
        if confirmed {
            capture_cancel_dirty.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        confirmed
    }

    /// Immediately halts ALL active computer-use sessions and leases across every thread on this
    /// host (triggered by physical Esc or Stop all), immediately kills/aborts any active driver
    /// without waiting for `inner`, enters an explicit emergency-stopped state requiring human
    /// resume (never auto-resuming), and notifies live control-state observers.
    pub async fn emergency_stop_all(&self, reason: &str) -> EmergencyStopReport {
        let handle = self.stop_handle();
        let (now, normalized, newly_stopped, inflight_threads) =
            handle.trigger_emergency_stop_now(reason);
        let halted_threads = {
            let mut inner = self.inner.lock().await;
            handle
                .finish_cleanup_locked(&mut inner, inflight_threads)
                .await
        };
        let _ = self.set_cursor_badge_fields(1, false);
        if newly_stopped {
            handle
                .record_emergency_stop_for(&halted_threads, &normalized)
                .await;
        }
        self.live_frames_signal.bump();
        EmergencyStopReport {
            stopped_at: now,
            reason: normalized,
            halted_threads,
        }
    }

    /// Convenience wrapper for the physical `Esc` emergency stop trigger.
    pub async fn emergency_stop_esc(&self) -> EmergencyStopReport {
        self.emergency_stop_all(EMERGENCY_STOP_ESC_REASON).await
    }

    /// Explicitly resumes computer use after an emergency stop. Returns true when an active
    /// emergency stop was cleared.
    pub fn resume_from_emergency_stop(&self) -> bool {
        let resumed = self.pause().resume_from_emergency_stop(now_ms());
        if resumed {
            *self.ready.lock().expect("ready cache") = None;
            self.stop_handle()
                .publish_state(goat2_contracts::ComputerUseControlState::default());
            self.live_frames_signal.bump();
        }
        resumed
    }

    pub fn is_emergency_stopped(&self) -> bool {
        self.pause().is_emergency_stopped()
    }

    pub fn emergency_stop_state(&self) -> Option<EmergencyStopState> {
        self.pause().emergency_stop_state().cloned()
    }

    /// Records a driver readiness drop / unexpected transport loss: evicts the dead driver,
    /// releases all active leases so nothing remains permanently stuck, retires driver reads,
    /// and invalidates the readiness cache so the next call recovers cleanly.
    pub async fn record_driver_drop(&self) {
        let mut inner = self.inner.lock().await;
        self.handle_driver_drop_locked(&mut inner).await;
    }

    async fn handle_driver_drop_locked(&self, inner: &mut Inner) {
        self.live_control_state.revoke_all();
        *self.ready.lock().expect("ready cache") = None;
        self.record_zero_rt_crash(inner);
        inner.timeout_suspect = false;
        inner.session_recycle_pending = false;
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .reset_for_new_driver();
        self.hide_all_cursors(CursorHideReason::Ended);
        let released = inner.leases.release_all();
        let now = now_ms();
        {
            let mut pause = self.pause();
            for thread in &released {
                pause.owner_ended(thread.as_str(), now);
            }
        }
        let confirmed = Self::stop_driver_and_monitor(
            &self.active_kill,
            &self.capture_cancel_dirty,
            &self.unconfirmed_stop_fenced,
            self.stop_shutdown_timeout(),
            inner,
        )
        .await;
        self.activity_handle().clear_all();
        if !confirmed {
            inner.unconfirmed_stop_fence = true;
            self.unconfirmed_stop_fenced
                .store(true, std::sync::atomic::Ordering::SeqCst);
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_active_for_suppression();
            hide_active_overlay_with_reason(&self.active_kill, "stop_unconfirmed");
            self.hide_all_cursors(CursorHideReason::Ended);
            self.live_frames_signal.bump();
        }
        *self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let _ = self.set_cursor_badge_fields(
            1,
            self.pause().is_paused() || !inner.pending_approvals.is_empty(),
        );
    }

    /// Marks an unconfirmed driver stop: releases active leases, retires driver reads, clears
    /// the readiness cache, and fences follow-up mutating actions until recovery confirms a clean
    /// driver state.
    pub async fn record_unconfirmed_stop(&self) {
        let mut inner = self.inner.lock().await;
        self.mark_unconfirmed_stop_locked(&mut inner);
    }

    fn mark_unconfirmed_stop_locked(&self, inner: &mut Inner) {
        *self.ready.lock().expect("ready cache") = None;
        *self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_active_for_suppression();
        hide_active_overlay_with_reason(&self.active_kill, "stop_unconfirmed");
        self.hide_all_cursors(CursorHideReason::Ended);
        let released = inner.leases.release_all();
        let now = now_ms();
        {
            let mut pause = self.pause();
            for thread in &released {
                pause.owner_ended(thread.as_str(), now);
            }
        }
        inner.monitor = None;
        inner.cursor_synced = None;
        inner.unconfirmed_stop_fence = true;
        self.unconfirmed_stop_fenced
            .store(true, std::sync::atomic::Ordering::SeqCst);
        for bound in inner.bound.values_mut() {
            retire_driver_reads(bound);
        }
        self.live_frames_signal.bump();
    }

    /// Clears the unconfirmed-stop follow-up fence after recovery verification confirms no
    /// previously unconfirmed driver process is still alive.
    pub async fn confirm_driver_recovery(&self) {
        let mut inner = self.inner.lock().await;
        if inner.retain_alive_unconfirmed_stops() {
            for handle in &mut inner.unconfirmed_stops {
                handle.kill_now();
            }
            return;
        }
        self.clear_stop_fence_locked(&mut inner);
        if inner.driver.is_none() {
            self.capture_cancel_dirty
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn clear_stop_fence_locked(&self, inner: &mut Inner) {
        inner.unconfirmed_stop_fence = false;
        self.unconfirmed_stop_fenced
            .store(false, std::sync::atomic::Ordering::SeqCst);
        *self.ready.lock().expect("ready cache") = None;
        self.sync_overlay_settings();
        self.live_frames_signal.bump();
    }

    pub fn is_stop_fenced(&self) -> bool {
        self.unconfirmed_stop_fenced
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn emergency_stopped_error() -> AppError {
        not_sent(
            "computer_use_emergency_stopped",
            "Stopped computer use (Esc).",
            "Resume computer use explicitly before making a new request.",
        )
    }

    fn helper_unreachable_error() -> AppError {
        not_sent(
            "computer_use_helper_unreachable",
            "Helper did not answer.",
            "Helper did not answer. Quit and reopen GOAT 2, then check again.",
        )
    }

    fn driver_stop_unconfirmed_error() -> AppError {
        not_sent(
            "driver_stop_unconfirmed",
            "The previous computer use driver stop was not confirmed; follow-up actions are fenced until recovery.",
            "Observe the desktop or check readiness to confirm recovery before acting again.",
        )
    }

    fn driver_unavailable_error() -> AppError {
        AppError::new(
            "driver_unavailable",
            "The computer use driver stopped before the action could be sent.",
            Effect::NotSent,
        )
    }

    fn screen_paused_error() -> AppError {
        not_sent(
            "screen_paused",
            "Paused, you used the screen.",
            "Wait until the person resumes computer use, then observe and call again.",
        )
    }

    fn screen_locked_error() -> AppError {
        not_sent(
            "screen_locked",
            "The screen is locked.",
            "Ask the person to unlock the screen, then observe and call again.",
        )
    }

    /// Override the fallback enabled state (used by unit tests without a SettingsStore).
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled_default
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
        self.live_frames_signal.bump();
    }

    /// Whether computer use is currently enabled on this host (default true).
    pub fn is_enabled(&self) -> bool {
        if let Some(rx) = self
            .settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            return rx.borrow().computer_use_enabled;
        }
        self.enabled_default
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn disabled_error() -> AppError {
        not_sent(
            "computer_use_disabled",
            "Computer use is turned off in Settings > Permissions; no app was touched.",
            "Turn on Computer Use in Settings > Permissions, then make a new request.",
        )
    }

    /// Attach the desktop's permission guide (once).
    pub fn set_guide(&self, guide: Arc<dyn PermissionGuide>) {
        let _ = self.guide.set(guide);
    }

    /// True when any thread other than `current_thread` (or any thread at all when
    /// `current_thread` is `None`) currently has an in-flight computer-use call (`DF-704` Step 2
    /// drain guard).
    fn has_other_thread_in_flight(&self, current_thread: Option<&ThreadId>) -> bool {
        let threads = self
            .in_flight_threads
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match current_thread {
            Some(tid) => threads
                .iter()
                .any(|(other, count)| other != tid && *count > 0),
            None => {
                !threads.is_empty()
                    || self
                        .in_flight_calls
                        .load(std::sync::atomic::Ordering::Acquire)
                        > 0
            }
        }
    }

    /// `DF-704` Step 1: attempts to revive a dead session label on an existing live driver
    /// transport by re-issuing `start_session` followed by cursor settings sync.
    async fn revive_session_on_driver(
        &self,
        driver: &CuaDriver,
        session: &str,
        deadline: tokio::time::Instant,
    ) -> bool {
        let revive_deadline = (tokio::time::Instant::now() + Duration::from_secs(3)).min(deadline);
        if tokio::time::Instant::now() >= revive_deadline || driver.is_connection_lost() {
            return false;
        }
        let desired_cursor = self.cursor_config();
        let start_out =
            start_driver_cursor_session_for(driver, &desired_cursor, session, revive_deadline)
                .await;
        if !start_out.ok || start_out.transport_lost || driver.is_connection_lost() {
            return false;
        }
        let sync_out = sync_driver_cursor_for(
            driver,
            &driver_cursor_config(driver, &desired_cursor),
            session,
            revive_deadline,
        )
        .await;
        if sync_out.transport_lost || sync_out.session_dead || driver.is_connection_lost() {
            return false;
        }
        self.sync_overlay_settings();
        tracing::info!(
            target: "goat2_host::cua::engine",
            session = %session,
            "revived dead CUA driver session in-place via start_session (DF-704)"
        );
        true
    }

    /// `DF-704` Step 2: after in-place revival fails, recycles the cached driver ONLY when no
    /// other thread has an in-flight call (drain guard); otherwise defers recycle until drained.
    async fn apply_unrevived_session_dead_locked(
        &self,
        inner: &mut Inner,
        current_thread: Option<&ThreadId>,
    ) -> SessionRecoveryOutcome {
        inner.cursor_synced = None;
        if inner
            .driver
            .as_ref()
            .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
            return SessionRecoveryOutcome::RecycledDriver;
        }
        if !self.has_other_thread_in_flight(current_thread) {
            tracing::warn!(
                target: "goat2_host::cua::engine",
                generation = inner.generation,
                "DF-704: start_session revival failed and no other thread is in flight; recycling cached driver"
            );
            self.handle_driver_drop_locked(inner).await;
            SessionRecoveryOutcome::RecycledDriver
        } else {
            tracing::warn!(
                target: "goat2_host::cua::engine",
                generation = inner.generation,
                "DF-704: start_session revival failed while another thread is in flight; deferring driver recycle until drained"
            );
            inner.session_recycle_pending = true;
            SessionRecoveryOutcome::DeferredRecycleInFlight
        }
    }

    /// `DF-704` Steps 1–4 unified dead-session recovery:
    /// - Step 3: returns `NotSessionDead` immediately for any non-dead code (strictly excluding
    ///   protocol errors `session_required` / `transport_lease_required` and `session_revoked`).
    /// - Step 1: re-issues `start_session` on the existing transport with `goat-host-<generation>`.
    /// - Step 2: only recycles the cached driver if revival fails AND no other thread is in flight.
    async fn recover_dead_session_locked(
        &self,
        inner: &mut Inner,
        envelope: &Value,
        current_thread: Option<&ThreadId>,
        deadline: tokio::time::Instant,
    ) -> SessionRecoveryOutcome {
        if !is_session_dead_envelope(envelope) {
            return SessionRecoveryOutcome::NotSessionDead;
        }
        if is_driver_connection_lost(envelope)
            || inner.driver.is_none()
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
            return SessionRecoveryOutcome::RecycledDriver;
        }
        inner.cursor_synced = None;
        let session = host_cursor_session_for_generation(inner.generation);
        let desired_cursor = self.cursor_config();
        let revived = {
            let driver = inner.driver.as_ref().expect("checked above");
            self.revive_session_on_driver(driver, &session, deadline)
                .await
        };
        if revived {
            inner.session_recycle_pending = false;
            inner.cursor_synced = Some((inner.generation, desired_cursor));
            return SessionRecoveryOutcome::RevivedOnExistingTransport;
        }
        self.apply_unrevived_session_dead_locked(inner, current_thread)
            .await
    }

    /// The running driver, restarted when the apps it must admit changed. A restart retires every
    /// bound window's driver-held reads and pushes the host's pinned cursor policy to the driver.
    async fn driver<'a>(
        &self,
        inner: &'a mut Inner,
        admit_app: Option<&str>,
        deadline: tokio::time::Instant,
    ) -> Result<&'a CuaDriver, AppError> {
        self.driver_for_thread(inner, admit_app, None, deadline)
            .await
    }

    /// Like [Self::driver], passing `current_thread` so deferred `DF-704` dead-session recycles
    /// honor the per-thread drain guard.
    async fn driver_for_thread<'a>(
        &self,
        inner: &'a mut Inner,
        admit_app: Option<&str>,
        current_thread: Option<&ThreadId>,
        deadline: tokio::time::Instant,
    ) -> Result<&'a CuaDriver, AppError> {
        if inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops() {
            return Err(Self::driver_stop_unconfirmed_error());
        }
        if let Some(until) = inner.crash_loop_cooldown_until {
            if tokio::time::Instant::now() < until {
                return Err(Self::crash_loop_error());
            }
            inner.crash_loop_cooldown_until = None;
            inner.zero_rt_consecutive_crashes = 0;
        }
        let mut wanted = inner.admitted.clone();
        if let Some(app) = admit_app {
            wanted.insert(app.to_owned());
        }
        let desired_cursor = self.cursor_config();
        let capture_dirty = self
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire);
        let recycling_suspect = inner.timeout_suspect
            || (inner.session_recycle_pending && !self.has_other_thread_in_flight(current_thread));
        #[allow(clippy::unnecessary_unwrap)]
        if inner.driver.is_some()
            && !capture_dirty
            && !recycling_suspect
            && wanted == inner.admitted
            && !inner.driver.as_ref().expect("checked").is_connection_lost()
        {
            let sync_key = (inner.generation, desired_cursor.clone());
            if inner.cursor_synced.as_ref() != Some(&sync_key) {
                let d = inner.driver.as_ref().expect("checked");
                let session = host_cursor_session_for_generation(inner.generation);
                let sync_deadline =
                    (tokio::time::Instant::now() + Duration::from_secs(3)).min(deadline);
                let out = sync_driver_cursor_for(
                    d,
                    &driver_cursor_config(d, &desired_cursor),
                    &session,
                    sync_deadline,
                )
                .await;
                if out.transport_lost
                    || inner
                        .driver
                        .as_ref()
                        .is_some_and(CuaDriver::is_connection_lost)
                {
                    self.handle_driver_drop_locked(inner).await;
                    if inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops() {
                        return Err(Self::driver_stop_unconfirmed_error());
                    }
                    if let Some(until) = inner.crash_loop_cooldown_until
                        && tokio::time::Instant::now() < until
                    {
                        return Err(Self::crash_loop_error());
                    }
                } else if out.session_dead {
                    let dead_env = json!({
                        "result": {
                            "isError": true,
                            "structuredContent": {"code": "session_ended"}
                        }
                    });
                    match self
                        .recover_dead_session_locked(inner, &dead_env, current_thread, deadline)
                        .await
                    {
                        SessionRecoveryOutcome::RevivedOnExistingTransport
                        | SessionRecoveryOutcome::DeferredRecycleInFlight => {
                            if inner.driver.is_some() {
                                return Ok(inner.driver.as_ref().expect("checked"));
                            }
                        }
                        SessionRecoveryOutcome::RecycledDriver
                        | SessionRecoveryOutcome::NotSessionDead => {
                            if inner.unconfirmed_stop_fence
                                || inner.retain_alive_unconfirmed_stops()
                            {
                                return Err(Self::driver_stop_unconfirmed_error());
                            }
                            if let Some(until) = inner.crash_loop_cooldown_until
                                && tokio::time::Instant::now() < until
                            {
                                return Err(Self::crash_loop_error());
                            }
                        }
                    }
                } else {
                    self.sync_overlay_settings();
                    if out.settled_for_cache() {
                        inner.cursor_synced = Some(sync_key);
                    }
                    return Ok(inner.driver.as_ref().expect("checked"));
                }
            } else {
                return Ok(inner.driver.as_ref().expect("checked"));
            }
        }
        let late = || {
            let phase = self.startup_phase.get();
            tracing::warn!(
                target: "goat2_host::cua::engine",
                startup_phase = phase.as_str(),
                "computer use driver startup timed out"
            );
            Self::startup_timeout_error(phase)
        };
        if let Some(old) = inner.driver.take() {
            if old.transport() == DriverTransport::EmbeddedDaemon {
                let mut emitter = self.cursor_emitter.lock().await;
                let _ = forget_all_host_cursors(&old, &mut emitter).await;
            }
            inner.cursor_synced = None;
            inner.timeout_suspect = false;
            inner.session_recycle_pending = false;
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reset_for_new_driver();
            let timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
            let confirmed = Self::shutdown_driver_cancel_safe(
                &self.active_kill,
                &self.unconfirmed_stop_fenced,
                inner,
                old,
                timeout,
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
                return Err(Self::driver_stop_unconfirmed_error());
            }
            self.capture_cancel_dirty
                .store(false, std::sync::atomic::Ordering::SeqCst);
        } else if inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops() {
            return Err(Self::driver_stop_unconfirmed_error());
        } else {
            inner.timeout_suspect = false;
            inner.session_recycle_pending = false;
            self.capture_cancel_dirty
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        if inner.unconfirmed_stop_fence || inner.retain_alive_unconfirmed_stops() {
            return Err(Self::driver_stop_unconfirmed_error());
        }
        let (max_respawns, respawn_window) = self.respawn_cap();
        let now_instant = tokio::time::Instant::now();
        while inner
            .respawn_timestamps
            .front()
            .is_some_and(|at| now_instant.saturating_duration_since(*at) >= respawn_window)
        {
            inner.respawn_timestamps.pop_front();
        }
        if inner.respawn_timestamps.len() >= max_respawns {
            inner.crash_loop_cooldown_until = Some(now_instant + self.crash_loop_cooldown());
            return Err(Self::crash_loop_error());
        }
        inner.respawn_timestamps.push_back(now_instant);
        let cold_resolve_started = std::time::Instant::now();
        // Re-resolve and cryptographically verify the helper immediately before spawning it.
        self.startup_phase.set(DriverStartupPhase::Resolve);
        let (launch, diagnostic_reason) = tokio::time::timeout_at(
            deadline,
            self.resolve_launch_with_diagnostic(super::driver::is_helper_busy()),
        )
        .await
        .map_err(|_| late())?;
        let Some(launch) = launch else {
            return Err(Self::missing_driver_error(
                std::env::current_exe().ok().as_deref(),
                diagnostic_reason.as_deref(),
                self.data_dir.is_some(),
            ));
        };
        let transport = self.effective_transport(&launch);
        let apps: Vec<AdmittedApp> = wanted.iter().cloned().map(admitted_app_from_id).collect();
        let manifest = capability_manifest(&apps, None);
        let mask_policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env());
        let mask_env = mask_policy.to_driver_env();
        let callbacks = self.build_driver_callbacks();
        let embedded_callbacks_for_driver =
            (transport == DriverTransport::EmbeddedDaemon).then(|| self.build_driver_callbacks());
        self.startup_phase.set(DriverStartupPhase::Spawn);
        let started = self
            .start_within_deadline(
                deadline,
                CuaDriver::start_with_transport_and_phase(
                    &launch,
                    transport,
                    &manifest,
                    callbacks,
                    &mask_env,
                    Some(&self.startup_phase),
                ),
            )
            .await
            .map_err(|_| {
                self.record_zero_rt_crash(inner);
                late()
            })?;
        let driver = started.map_err(|e| {
            let phase = self.startup_phase.get();
            tracing::warn!(
                target: "goat2_host::cua::engine",
                startup_phase = phase.as_str(),
                "driver start: {e}"
            );
            self.record_zero_rt_crash(inner);
            if let Some(until) = inner.crash_loop_cooldown_until
                && tokio::time::Instant::now() < until
            {
                return Self::crash_loop_error();
            }
            if launch.helper.is_some() {
                Self::helper_unreachable_error()
            } else {
                not_sent(
                    "computer_use_unavailable",
                    "The computer use driver did not start.",
                    "Quit and reopen GOAT 2, then make a new request.",
                )
            }
        })?;
        // Register the lock-free kill handle immediately so Esc / Stop all can kill the child
        // even during initial cursor sync.
        *self.active_kill.lock().unwrap_or_else(|e| e.into_inner()) = Some(driver.kill_handle());
        *self
            .embedded_callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = embedded_callbacks_for_driver;

        inner.generation += 1;
        inner.timeout_suspect = false;
        inner.session_recycle_pending = false;
        inner.answered_calls_in_generation = 0;
        let session = host_cursor_session_for_generation(inner.generation);
        self.cursor_emitter.lock().await.on_reconnect();
        self.startup_phase.set(DriverStartupPhase::SessionInit);
        // Initialize the host cursor session (`start_session`) before any cursor is drawn, then
        // apply typed cursor settings. Record `(generation, desired_cursor)` once the sync
        // completes on a live transport so older drivers lacking an optional cursor tool do not
        // repeat setup calls on every subsequent app call.
        let sync_deadline = (tokio::time::Instant::now() + Duration::from_secs(3)).min(deadline);
        let start_out =
            start_driver_cursor_session_for(&driver, &desired_cursor, &session, sync_deadline)
                .await;
        if start_out.transport_lost {
            let confirmed = Self::shutdown_driver_cancel_safe(
                &self.active_kill,
                &self.unconfirmed_stop_fenced,
                inner,
                driver,
                self.stop_shutdown_timeout(),
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
            }
            self.record_zero_rt_crash(inner);
            if let Some(until) = inner.crash_loop_cooldown_until
                && tokio::time::Instant::now() < until
            {
                return Err(Self::crash_loop_error());
            }
            return Err(not_sent(
                "computer_use_unavailable",
                "The computer use driver closed during session startup.",
                "Observe the desktop and try again.",
            ));
        }
        if tokio::time::Instant::now() >= deadline {
            let confirmed = Self::shutdown_driver_cancel_safe(
                &self.active_kill,
                &self.unconfirmed_stop_fenced,
                inner,
                driver,
                self.stop_shutdown_timeout(),
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
            }
            self.record_zero_rt_crash(inner);
            return Err(late());
        }
        let sync_out = sync_driver_cursor_for(
            &driver,
            &driver_cursor_config(&driver, &desired_cursor),
            &session,
            sync_deadline,
        )
        .await;
        if sync_out.transport_lost {
            let confirmed = Self::shutdown_driver_cancel_safe(
                &self.active_kill,
                &self.unconfirmed_stop_fenced,
                inner,
                driver,
                self.stop_shutdown_timeout(),
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
            }
            self.record_zero_rt_crash(inner);
            if let Some(until) = inner.crash_loop_cooldown_until
                && tokio::time::Instant::now() < until
            {
                return Err(Self::crash_loop_error());
            }
            return Err(not_sent(
                "computer_use_unavailable",
                "The computer use driver closed during cursor setup.",
                "Observe the desktop and try again.",
            ));
        }
        if sync_out.settled_for_cache() {
            inner.cursor_synced = Some((inner.generation, desired_cursor.clone()));
        }
        if !desired_cursor.effective_enabled() && !desired_cursor.cursor_window_border {
            driver.send_overlay(json!({"op": "hide", "reason": "idle", "overlayOnly": true}));
        }
        inner.admitted = wanted;
        inner.last_apps_list = None;
        self.live_frames_signal.bump();
        for bound in inner.bound.values_mut() {
            retire_driver_reads(bound);
        }
        for observations in inner.observations.values_mut() {
            *observations = ScreenObservations::default();
        }
        inner.last_driver_resolve_ms = Some(
            cold_resolve_started
                .elapsed()
                .as_millis()
                .min(u64::MAX as u128) as u64,
        );
        Ok(inner.driver.insert(driver))
    }

    /// Applies any revocations recorded on the desk since the last call: drops both in-memory
    /// approvals (keeping any Deny for the current run) and active leases for the revoked app.
    fn drain_revocations(&self, inner: &mut Inner) {
        if self.desk.take_revoke_all() {
            inner.approvals.drop_cached_allows();
            inner.leases.release_all();
            let all_keys: Vec<(ThreadId, String)> = inner.bound.keys().cloned().collect();
            for (thread, target_id) in all_keys {
                inner.drop_bound_target(&thread, &target_id, "permission_denied");
            }
            self.live_approved
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            self.live_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            self.live_target_bounds
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            self.live_control_state.revoke_all();
            self.live_frames_signal.bump();
        }
        for (thread, revoked) in self.desk.take_revocations() {
            inner.approvals.revoke(&thread, &revoked);
            inner.leases.release_app(&thread, &revoked);
            self.live_control_state.revoke_app(Some(&thread), &revoked);
            let revoked_key = app_key(&revoked);
            inner.drop_revoked_app_targets(&thread, &revoked_key, "permission_denied");
            if let Some(apps) = self
                .live_approved
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&thread)
            {
                apps.remove(&revoked_key);
            }
            if let Some(entries) = self
                .live_targets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&thread)
            {
                entries.retain(|entry| {
                    app_key(entry.bundle_id.as_deref().unwrap_or(&entry.app_id)) != revoked_key
                });
            }
            self.live_frames_signal.bump();
        }
    }

    /// The approval gate for one app (per-session and thread-scoped admission).
    async fn approved(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        app: &str,
    ) -> Result<(), AppError> {
        self.drain_revocations(inner);
        if self.desk.plan_mode(&ctx.thread).await {
            return Err(not_sent(
                "plan_mode_read_only",
                "Computer use is refused while this thread is in Plan mode (read-only).",
                "Switch out of Plan mode before using desktop apps.",
            ));
        }
        if super::approvals::is_excluded(app) {
            return Err(not_sent(
                "app_excluded",
                "GOAT never controls this app.",
                "Do this step another way, or ask the person to do it.",
            ));
        }
        let pending_key = (ctx.thread.clone(), app_key(app));
        let run_key = (ctx.thread.clone(), ctx.run_id.clone());
        let person = match inner.person_runs.get(&run_key) {
            Some(person) => *person,
            None => {
                let person = self.desk.person_started(&ctx.thread, &ctx.run_id).await;
                if inner.person_runs.len() >= 4096 {
                    inner.person_runs.clear();
                }
                inner.person_runs.insert(run_key, person);
                person
            }
        };
        self.live_person_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(ctx.thread.clone(), person);
        // Owner policy: `RuntimeMode::FullAccess` auto-admits non-excluded Computer Use apps on
        // person-started non-Plan runs, while still respecting explicit `AppAnswer::Deny` for
        // this run (plus excluded apps, secure-input password protection, and emergency stop).
        if person && self.desk.full_access(&ctx.thread).await {
            if matches!(
                inner
                    .approvals
                    .verdict_in_run(&ctx.thread, &ctx.run_id, app, person),
                AppVerdict::Denied
            ) {
                self.record_live_denied(&ctx.thread, app);
                if inner.pending_approvals.remove(&pending_key) {
                    self.pending_approval_count.store(
                        inner.pending_approvals.len(),
                        std::sync::atomic::Ordering::Release,
                    );
                    self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                }
                return Err(not_sent(
                    "app_denied",
                    "The person denied this app for this run.",
                    "Do not use this app in this run; tell the person what you needed it for.",
                ));
            }
            if matches!(
                self.desk.answer(&ctx.thread, &ctx.run_id, app).await,
                Some(AppAnswer::Deny)
            ) {
                let _ = inner
                    .approvals
                    .answer(&ctx.thread, &ctx.run_id, app, AppAnswer::Deny);
                self.record_live_denied(&ctx.thread, app);
                if inner.pending_approvals.remove(&pending_key) {
                    self.pending_approval_count.store(
                        inner.pending_approvals.len(),
                        std::sync::atomic::Ordering::Release,
                    );
                    self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                }
                return Err(not_sent(
                    "app_denied",
                    "The person denied this app for this run.",
                    "Do not use this app in this run; tell the person what you needed it for.",
                ));
            }
            // Keep FullAccess auto-admission out of `live_approved` (explicit grants only) so
            // narrowing runtime_mode during the run immediately stops capture without an explicit grant.
            self.live_frames_signal.bump();
            if inner.pending_approvals.remove(&pending_key) {
                self.pending_approval_count.store(
                    inner.pending_approvals.len(),
                    std::sync::atomic::Ordering::Release,
                );
                self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
            }
            return Ok(());
        }
        match inner
            .approvals
            .verdict_in_run(&ctx.thread, &ctx.run_id, app, person)
        {
            AppVerdict::Allowed => {
                self.record_live_approved(&ctx.thread, app);
                if inner.pending_approvals.remove(&pending_key) {
                    self.pending_approval_count.store(
                        inner.pending_approvals.len(),
                        std::sync::atomic::Ordering::Release,
                    );
                    self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                }
                return Ok(());
            }
            AppVerdict::Denied => {
                self.record_live_denied(&ctx.thread, app);
                if inner.pending_approvals.remove(&pending_key) {
                    self.pending_approval_count.store(
                        inner.pending_approvals.len(),
                        std::sync::atomic::Ordering::Release,
                    );
                    self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                }
                return Err(not_sent(
                    "app_denied",
                    "The person denied this app for this run.",
                    "Do not use this app in this run; tell the person what you needed it for.",
                ));
            }
            AppVerdict::Excluded => {
                return Err(not_sent(
                    "app_excluded",
                    "GOAT never controls this app.",
                    "Do this step another way, or ask the person to do it.",
                ));
            }
            AppVerdict::Ask => {}
        }
        // Always consult any explicit same-run answer on the desk before FullAccess or Always
        // allow so an explicit same-run Deny is never bypassed.
        if let Some(answer) = self.desk.answer(&ctx.thread, &ctx.run_id, app).await
            && inner
                .approvals
                .answer(&ctx.thread, &ctx.run_id, app, answer)
                .is_ok()
        {
            return Box::pin(self.approved(inner, ctx, app)).await;
        }
        // Owner policy: `RuntimeMode::FullAccess` auto-admits non-excluded Computer Use apps and
        // actions with zero human approval prompts ONLY for person-started runs with no explicit
        // same-run denial (unattended bot/schedule/subagent runs still require explicit approval;
        // secure-input password protection and human emergency stop remain enforced).
        if person && self.desk.full_access(&ctx.thread).await {
            // Keep FullAccess auto-admission out of `live_approved` (explicit grants only).
            self.live_frames_signal.bump();
            if inner.pending_approvals.remove(&pending_key) {
                self.pending_approval_count.store(
                    inner.pending_approvals.len(),
                    std::sync::atomic::Ordering::Release,
                );
                self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
            }
            return Ok(());
        }
        // An earlier run's Always allow (persisted in the thread's log, unless revoked since)
        // holds for this run too when a person started it, unless this run denied it.
        if person
            && self.desk.always_allowed(&ctx.thread, app).await
            && inner
                .approvals
                .answer(&ctx.thread, &ctx.run_id, app, AppAnswer::AlwaysAllow)
                .is_ok()
        {
            return Box::pin(self.approved(inner, ctx, app)).await;
        }
        if !self.desk.run_active(&ctx.thread).await {
            return Err(not_sent(
                "run_ended",
                "This run has already ended; no new app approval request was opened.",
                "Start a new run before requesting app access.",
            ));
        }
        if self.desk.ask(&ctx.thread, &ctx.run_id, app).await.is_err() {
            return Err(not_sent(
                "app_needs_approval",
                "This app needs the person's approval, and the request could not be opened.",
                "Ask the person in the conversation to allow the app, then make a new request.",
            ));
        }
        if inner.pending_approvals.insert(pending_key) {
            self.pending_approval_count.store(
                inner.pending_approvals.len(),
                std::sync::atomic::Ordering::Release,
            );
            self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        }
        self.pause_thread_cursors(&ctx.thread, CursorHideReason::Idle);
        Err(not_sent(
            "app_needs_approval",
            "The person has not allowed this app yet.",
            "Tell the person GOAT is asking to use the app (Allow once, Always allow or Deny), wait for the answer, then call again.",
        ))
    }

    fn bound_key(ctx: &AppCallCtx) -> Option<(ThreadId, String)> {
        let id = ctx.target_ref.as_ref()?.get("id")?.as_str()?;
        Some((ctx.thread.clone(), id.to_owned()))
    }

    /// The bound window for this call, created from bind_app's answer on its first use.
    #[allow(clippy::result_large_err)] // AppError is the crate-wide CUA error type.
    fn bound_window<'a>(
        inner: &'a mut Inner,
        ctx: &AppCallCtx,
    ) -> Result<&'a mut BoundWindow, AppError> {
        let target_id = ctx
            .target_ref
            .as_ref()
            .and_then(|r| r.get("id"))
            .and_then(Value::as_str);
        let stale = |stale_map: &HashMap<ThreadId, StaleTargets>| {
            if let Some(st) = stale_map.get(&ctx.thread)
                && let Some(id) = target_id
                && st.stale_target_step_for(None, id, None).is_some()
            {
                return app_error(&st.stale_target_for(None, Some(id)));
            }
            not_sent(
                "stale_reference",
                "The target is not bound on this host.",
                "Bind the window again with screen.app(...).",
            )
        };
        let (binding, key) = match (ctx.binding, Self::bound_key(ctx)) {
            (Some(b), Some(k)) => (b, k),
            _ => return Err(stale(&inner.stale_targets)),
        };
        let pid = match u64::try_from(binding.pid) {
            Ok(pid) => pid,
            Err(_) => return Err(stale(&inner.stale_targets)),
        };
        if !inner.bound.contains_key(&key) {
            let Some((app_id, bundle_id)) = inner
                .bindings
                .get(&(ctx.thread.clone(), pid, binding.window_id))
                .cloned()
            else {
                return Err(stale(&inner.stale_targets));
            };
            let target_ref = ctx.target_ref.clone().expect("keyed above");
            let mut bound = BoundWindow::new(target_ref, pid, binding.window_id, app_id);
            bound.bundle_id = bundle_id;
            bound.connection_generation = inner.generation;
            if let Some((cell_id, windows)) =
                inner.bound_windows_cache.get(&(ctx.thread.clone(), pid))
            {
                bound.bound_windows = Some(windows.clone());
                bound.bound_in_cell_id = Some(cell_id.clone());
            }
            inner.bound.insert(key.clone(), bound);
        }
        let stale_err = if inner
            .bound
            .get(&key)
            .is_some_and(|b| b.pid != pid || b.window_id != binding.window_id)
        {
            Some(stale(&inner.stale_targets))
        } else {
            None
        };
        if let Some(err) = stale_err {
            return Err(err);
        }
        let bound = inner.bound.get_mut(&key).expect("inserted");
        if let Some(target_ref) = &ctx.target_ref {
            bound.target_ref = target_ref.clone();
        }
        Ok(bound)
    }

    async fn list(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        method: AppMethod,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let (tool, key) = if method == AppMethod::ListApps {
            ("list_apps", ListKey::Apps)
        } else {
            ("list_windows", ListKey::Windows)
        };
        let requested_pid = args
            .get("pid")
            .and_then(Value::as_u64)
            .filter(|pid| tool == "list_windows" && *pid > 0);
        let no_admitted_apps = inner.admitted.is_empty();
        let driver = self
            .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
            .await?;
        let (mut reply, used_filter, host_filter_pid) = match requested_pid {
            // cua-driver scopes `list_windows({ pid })` to `resources.apps` in the capability
            // manifest, while unfiltered `list_windows({})` uses `resources.desktop.display`.
            // When no app is admitted yet (or the target PID's app is not yet admitted), query
            // display windows and filter by PID on the host so `screen.app({ bundleId })` can
            // discover a running app's window before `bind_app` runs approval + manifest admission.
            Some(pid) if no_admitted_apps => {
                let unfiltered = json!({});
                let reply = driver
                    .call_envelope(tool, unfiltered.clone(), ctx.deadline)
                    .await;
                (reply, unfiltered, Some(pid))
            }
            Some(pid) => {
                let scoped = json!({"pid": pid});
                let reply = driver
                    .call_envelope(tool, scoped.clone(), ctx.deadline)
                    .await;
                if self.dispatch_embedded_daemon_signals_for_driver(driver, &reply.envelope) {
                    return Err(Self::emergency_stopped_error());
                }
                let manifest_refused = is_list_windows_manifest_refusal(&reply.envelope);
                if manifest_refused && !is_driver_connection_lost(&reply.envelope) {
                    let unfiltered = json!({});
                    let fallback = driver
                        .call_envelope(tool, unfiltered.clone(), ctx.deadline)
                        .await;
                    (fallback, unfiltered, Some(pid))
                } else {
                    (reply, scoped, None)
                }
            }
            None => {
                let empty = json!({});
                let reply = driver
                    .call_envelope(tool, empty.clone(), ctx.deadline)
                    .await;
                (reply, empty, None)
            }
        };
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome(inner, &reply.envelope);
        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped
            && self
                .recover_dead_session_locked(
                    inner,
                    &reply.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            reply = live_driver
                .call_envelope(tool, used_filter.clone(), ctx.deadline)
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
            Self::record_driver_call_outcome(inner, &reply.envelope);
            if is_driver_connection_lost(&reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
        }
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(error) = driver_error(&reply.envelope, Some(tool), Some(&used_filter)) {
            return Err(app_error(&error));
        }
        let filtered_value = host_filter_pid.map(|pid| {
            filter_listed_windows_by_pid(driver_value(&reply.envelope), pid)
                .unwrap_or_else(|| json!({"windows": [], "count": 0}))
        });
        let value_ref = filtered_value
            .as_ref()
            .or_else(|| driver_value(&reply.envelope));
        if key == ListKey::Apps
            && let Some(apps) = value_ref
                .and_then(|v| v.get("apps"))
                .and_then(Value::as_array)
        {
            inner.last_apps_list =
                Some((inner.generation, std::time::Instant::now(), apps.clone()));
        }
        let holders = inner.leases.app_holders(&ctx.thread, now_ms());
        let affordable = ctx
            .deadline
            .saturating_duration_since(tokio::time::Instant::now())
            >= Duration::from_millis(1000);
        let app_rows: Option<Vec<Value>> = if needs_app_listing(key, &holders, affordable) {
            let cached = inner
                .last_apps_list
                .as_ref()
                .and_then(|(cached_gen, at, rows)| {
                    (*cached_gen == inner.generation && at.elapsed() < Duration::from_secs(2))
                        .then(|| rows.clone())
                });
            if let Some(rows) = cached {
                Some(rows)
            } else if let Some(live_driver) = inner.driver.as_ref()
                && !live_driver.is_connection_lost()
            {
                let apps_reply = live_driver
                    .call_envelope("list_apps", json!({}), ctx.deadline)
                    .await;
                let person_stopped =
                    self.dispatch_embedded_daemon_signals(inner, &apps_reply.envelope);
                Self::record_driver_call_outcome(inner, &apps_reply.envelope);
                if is_driver_connection_lost(&apps_reply.envelope)
                    || inner
                        .driver
                        .as_ref()
                        .is_some_and(CuaDriver::is_connection_lost)
                {
                    self.handle_driver_drop_locked(inner).await;
                    if person_stopped {
                        return Err(Self::emergency_stopped_error());
                    }
                    None
                } else if person_stopped {
                    return Err(Self::emergency_stopped_error());
                } else if driver_error(&apps_reply.envelope, Some("list_apps"), None).is_none()
                    && let Some(rows) = driver_value(&apps_reply.envelope)
                        .and_then(|v| v.get("apps"))
                        .and_then(Value::as_array)
                {
                    inner.last_apps_list =
                        Some((inner.generation, std::time::Instant::now(), rows.clone()));
                    Some(rows.clone())
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        let discovered = with_holders(
            value_ref,
            key,
            Some(&holders),
            app_rows.as_deref(),
            ctx.limits.return_bytes as usize,
        );
        Ok(AppReply {
            value: discovered.value.unwrap_or(Value::Null),
            effect: Effect::NotSent,
            image: None,
        })
    }

    /// Resolves the window the cell named against the driver's own lists; the dispatcher mints
    /// the targetRef from the binding answered here.
    async fn bind(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let string = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let mut bundle_id = string("bundle_id").or_else(|| string("bundleId"));
        let name = string("name");
        let raw_bundle_arg = args.get("bundle_id").or_else(|| args.get("bundleId"));
        let raw_window_arg = args.get("window_id").or_else(|| args.get("windowId"));
        let requested_windowless = raw_window_arg.and_then(Value::as_u64) == Some(0);
        let mut requested = raw_window_arg.and_then(Value::as_u64).filter(|w| *w > 0);
        if let Some(raw_mention) = args.get("mentionId").or_else(|| args.get("mention_id")) {
            let Some(mention_id) = raw_mention.as_str().filter(|s| {
                !s.is_empty() && !s.trim().is_empty() && !s.chars().any(char::is_control)
            }) else {
                return Err(not_sent(
                    "invalid_argument",
                    "mentionId must be a non-empty string without control characters.",
                    "Pass a mentionId from the turn's @app or @window context.",
                ));
            };
            if let Some(win_hint) = ctx.binding_hints.window_by_mention_id(mention_id) {
                if let Some(raw_bundle) = raw_bundle_arg
                    && raw_bundle.as_str() != Some(win_hint.app_bundle_id.as_str())
                {
                    return Err(not_sent(
                        "invalid_argument",
                        "bundleId does not match the server-provided window mention.",
                        "Pass either mentionId or its matching bundleId.",
                    ));
                }
                let hint_window_id = win_hint
                    .window_id
                    .parse::<u64>()
                    .ok()
                    .filter(|w| *w > 0)
                    .ok_or_else(|| {
                        not_sent(
                            "invalid_argument",
                            "The server-provided window mention has an invalid windowId.",
                            "Pass windowId from screen.discover().",
                        )
                    })?;
                if let Some(raw_win) = raw_window_arg {
                    let matches_u64 = raw_win.as_u64() == Some(hint_window_id);
                    let matches_str = raw_win.as_str() == Some(win_hint.window_id.as_str());
                    if !matches_u64 && !matches_str {
                        return Err(not_sent(
                            "invalid_argument",
                            "windowId does not match the server-provided window mention.",
                            "Pass either mentionId or its matching windowId.",
                        ));
                    }
                }
                bundle_id = Some(win_hint.app_bundle_id.clone());
                requested = Some(hint_window_id);
            } else if let Some(app_hint) = ctx.binding_hints.app_by_mention_id(mention_id) {
                if let Some(raw_bundle) = raw_bundle_arg
                    && raw_bundle.as_str() != Some(app_hint.app_bundle_id.as_str())
                {
                    return Err(not_sent(
                        "invalid_argument",
                        "bundleId does not match the server-provided app mention.",
                        "Pass either mentionId or its matching bundleId.",
                    ));
                }
                bundle_id = Some(app_hint.app_bundle_id.clone());
            } else {
                return Err(not_sent(
                    "unsupported",
                    "The current turn has no matching server-provided app or window mention.",
                    "Pass a mentionId from the turn's @app/@window context or use screen.discover().",
                ));
            }
        }
        let requested = match requested {
            Some(wid) => wid,
            None if requested_windowless => {
                if !cfg!(target_os = "macos") {
                    return Err(not_sent(
                        "target_missing",
                        "This app is running with no open window; open a window first.",
                        "Open a window in the app, then call screen.app(...) again.",
                    ));
                }
                if bundle_id.is_none() && name.is_none() {
                    return Err(not_sent(
                        "invalid_argument",
                        "bind_app with windowId 0 needs bundleId or name.",
                        "Pass bundleId or name for a windowless macOS app.",
                    ));
                }
                0
            }
            None => {
                return Err(not_sent(
                    "invalid_argument",
                    "bind_app needs a windowId.",
                    "Pass windowId from screen.discover(), with or without a name.",
                ));
            }
        };
        let mut apps = self
            .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
            .await?
            .call_envelope("list_apps", json!({}), ctx.deadline)
            .await;
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &apps.envelope);
        Self::record_driver_call_outcome(inner, &apps.envelope);
        if is_driver_connection_lost(&apps.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped
            && self
                .recover_dead_session_locked(inner, &apps.envelope, Some(&ctx.thread), ctx.deadline)
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            apps = live_driver
                .call_envelope("list_apps", json!({}), ctx.deadline)
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &apps.envelope);
            Self::record_driver_call_outcome(inner, &apps.envelope);
            if is_driver_connection_lost(&apps.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
        }
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(error) = driver_error(&apps.envelope, Some("list_apps"), None) {
            return Err(app_error(&error));
        }
        let listed = driver_value(&apps.envelope)
            .and_then(|v| v.get("apps"))
            .cloned();
        // The driver reads an app's windows only once the manifest admits it, so the app is
        // approved (and admitted) before its own windows are listed. Its bundle id is the cell's,
        // or the one list_apps gives the named app (preferring a running row when binding
        // windowless so a stale non-running row with a different bundle id cannot shadow it).
        let app_bundle = bundle_id.clone().or_else(|| {
            let rows = listed.as_ref()?.as_array()?;
            let extract = |app: &Value| {
                app.get("bundle_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        app.get("executable")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
                    .map(str::to_owned)
            };
            let matches_name = |app: &&Value| {
                name.is_some() && app.get("name").and_then(Value::as_str) == name.as_deref()
            };
            let preferred = if requested == 0 {
                rows.iter().find(|app| {
                    matches_name(app)
                        && app
                            .get("pid")
                            .and_then(Value::as_u64)
                            .is_some_and(|p| p > 0)
                        && app.get("running") != Some(&Value::Bool(false))
                })
            } else {
                None
            };
            preferred
                .or_else(|| rows.iter().find(matches_name))
                .and_then(extract)
        });
        if let Some(app) = &app_bundle {
            self.approved(inner, ctx, app).await?;
        }
        let driver = self
            .driver(inner, app_bundle.as_deref(), ctx.deadline)
            .await?;
        let pids: BTreeSet<u64> = listed
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|app| match &bundle_id {
                Some(b) => {
                    app.get("bundle_id").and_then(Value::as_str) == Some(b.as_str())
                        || app.get("executable").and_then(Value::as_str) == Some(b.as_str())
                }
                None => {
                    name.is_some() && app.get("name").and_then(Value::as_str) == name.as_deref()
                }
            })
            .filter_map(|app| app.get("pid").and_then(Value::as_u64))
            .collect();
        if bundle_id.is_some() && listed.as_ref().is_some_and(Value::is_array) && pids.is_empty() {
            return Err(app_error(&fail("target_missing", "")));
        }
        if requested == 0 {
            let matching_rows: Vec<&Value> = listed
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|app| {
                    let live = app
                        .get("pid")
                        .and_then(Value::as_u64)
                        .is_some_and(|p| p > 0)
                        && app.get("running") != Some(&Value::Bool(false));
                    if !live {
                        return false;
                    }
                    match &bundle_id {
                        Some(b) => {
                            app.get("bundle_id").and_then(Value::as_str) == Some(b.as_str())
                                || app.get("executable").and_then(Value::as_str) == Some(b.as_str())
                        }
                        None => {
                            name.is_some()
                                && app.get("name").and_then(Value::as_str) == name.as_deref()
                        }
                    }
                })
                .collect();
            let live_pids: BTreeSet<u64> = matching_rows
                .iter()
                .filter_map(|app| app.get("pid").and_then(Value::as_u64))
                .collect();
            if live_pids.is_empty() {
                return Err(app_error(&fail("target_missing", "")));
            }
            if live_pids.len() > 1 {
                return Err(not_sent(
                    "target_ambiguous",
                    "Multiple processes match this app without a windowId.",
                    "Pass windowId from screen.discover().",
                ));
            }
            let pid = *live_pids.iter().next().expect("single live pid");
            let app_row = matching_rows.first().copied();
            let row_bundle = app_row
                .and_then(|r| {
                    r.get("bundle_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            r.get("executable")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                        })
                })
                .map(str::to_owned)
                .or(bundle_id.clone());
            let app_id = row_bundle
                .clone()
                .or(name.clone())
                .unwrap_or_else(|| format!("pid {pid}"));
            if self.live_control_state.is_thread_pid_or_app_controlled(
                &ctx.thread,
                u32::try_from(pid).ok(),
                Some(&app_id),
            ) {
                return Err(not_sent(
                    "user_in_control",
                    "The person is currently controlling this app from live view.",
                    "Wait until the person gives back control, then observe and continue.",
                ));
            }
            if app_bundle.as_deref() != Some(app_id.as_str()) {
                self.approved(inner, ctx, &app_id).await?;
            }
            if row_bundle != app_bundle {
                let _ = self
                    .driver(inner, row_bundle.as_deref(), ctx.deadline)
                    .await?;
            }
            let app_name = app_row
                .and_then(|r| r.get("name").and_then(Value::as_str))
                .map(str::to_owned)
                .or_else(|| name.clone());
            inner.bindings.insert(
                (ctx.thread.clone(), pid, 0),
                (app_id.clone(), row_bundle.clone()),
            );
            self.activity_handle().touch_session(&ctx.thread);
            let mut value = Map::new();
            value.insert("pid".into(), json!(pid));
            value.insert("windowId".into(), json!(0));
            value.insert("hasWindow".into(), json!(false));
            value.insert("binding".into(), json!({"pid": pid, "windowId": 0}));
            if let Some(bundle) = row_bundle {
                value.insert("bundle_id".into(), json!(bundle));
            }
            if let Some(app_name) = app_name {
                value.insert("name".into(), json!(app_name));
            }
            return Ok(AppReply {
                value: Value::Object(value),
                effect: Effect::NotSent,
                image: None,
            });
        }
        let only_pid = (listed.as_ref().is_some_and(Value::is_array) && pids.len() == 1)
            .then(|| *pids.iter().next().expect("one"));
        let filter = match (only_pid, &bundle_id) {
            (Some(pid), _) => Some(json!({"pid": pid})),
            (None, Some(b)) if !listed.as_ref().is_some_and(Value::is_array) => {
                Some(json!({"app": b}))
            }
            _ => None,
        };
        let mut bundle_filtered =
            cfg!(target_os = "macos") && filter.as_ref().is_some_and(|f| f.get("app").is_some());
        let mut windows = driver
            .call_envelope(
                "list_windows",
                filter.clone().unwrap_or_else(|| json!({})),
                ctx.deadline,
            )
            .await;
        let mut person_stopped =
            self.dispatch_embedded_daemon_signals_for_driver(driver, &windows.envelope);
        let mut absence_unproven = false;
        let has_window = |reply: &EnvelopeReply| {
            driver_value(&reply.envelope)
                .and_then(|v| v.get("windows"))
                .and_then(Value::as_array)
                .is_some_and(|w| {
                    w.iter()
                        .any(|w| w.get("window_id") == Some(&json!(requested)))
                })
        };
        if !person_stopped
            && filter.is_some()
            && driver_value(&windows.envelope)
                .and_then(|v| v.get("windows"))
                .is_some_and(Value::is_array)
            && !has_window(&windows)
        {
            absence_unproven = !listing_proves_absent(driver_value(&windows.envelope), requested);
            windows = driver
                .call_envelope("list_windows", json!({}), ctx.deadline)
                .await;
            person_stopped =
                self.dispatch_embedded_daemon_signals_for_driver(driver, &windows.envelope);
            bundle_filtered = false;
        }
        if is_driver_connection_lost(&windows.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped
            && self
                .recover_dead_session_locked(
                    inner,
                    &windows.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            windows = live_driver
                .call_envelope(
                    "list_windows",
                    if bundle_filtered {
                        filter.clone().unwrap_or_else(|| json!({}))
                    } else {
                        json!({})
                    },
                    ctx.deadline,
                )
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &windows.envelope);
            if is_driver_connection_lost(&windows.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
        }
        Self::record_driver_call_outcome(inner, &windows.envelope);
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(error) = driver_error(&windows.envelope, Some("list_windows"), None) {
            return Err(app_error(&error));
        }
        let listed_windows = driver_value(&windows.envelope)
            .and_then(|v| v.get("windows"))
            .filter(|w| w.is_array());
        let Some(listed_windows) = listed_windows else {
            return Err(not_sent(
                "downstream_failure",
                "The window list came back incomplete, so nothing was bound.",
                "Try again.",
            ));
        };
        let matched = match_bind_window(
            listed.as_ref(),
            Some(listed_windows),
            bundle_id.as_deref(),
            name.as_deref(),
            requested,
            bundle_filtered,
        );
        let (pid, app_row, value) = match matched {
            Ok(found) => found,
            Err(error)
                if error.detail.as_deref() == Some("window_gone")
                    && (absence_unproven
                        || !listing_proves_absent(driver_value(&windows.envelope), requested)) =>
            {
                return Err(not_sent(
                    "downstream_failure",
                    "The driver's window list may be incomplete, so nothing was bound.",
                    "Try again.",
                ));
            }
            Err(error) => return Err(app_error(&error)),
        };
        let row_bundle = app_row
            .as_ref()
            .and_then(|r| {
                r.get("bundle_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        r.get("executable")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
            })
            .map(str::to_owned)
            .or(bundle_id.clone());
        let app_id = row_bundle
            .clone()
            .or(name.clone())
            .unwrap_or_else(|| format!("pid {pid}"));
        if self.live_control_state.is_thread_pid_or_app_controlled(
            &ctx.thread,
            u32::try_from(pid).ok(),
            Some(&app_id),
        ) {
            return Err(not_sent(
                "user_in_control",
                "The person is currently controlling this app from live view.",
                "Wait until the person gives back control, then observe and continue.",
            ));
        }
        if app_bundle.is_none() {
            self.approved(inner, ctx, &app_id).await?;
        }
        let app_name = app_row
            .as_ref()
            .and_then(|r| r.get("name").and_then(Value::as_str))
            .map(str::to_owned)
            .or_else(|| name.clone());
        let window_title = value
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned);
        inner.bindings.insert(
            (ctx.thread.clone(), pid, requested),
            (app_id.clone(), row_bundle.clone()),
        );
        if let Some(parsed_windows) = parse_window_list(driver_value(&windows.envelope), pid, None)
        {
            inner.bound_windows_cache.insert(
                (ctx.thread.clone(), pid),
                (ctx.cell_id.clone(), parsed_windows.clone()),
            );
            let tracker = inner.cell_tracker_mut(&ctx.thread, &ctx.cell_id);
            tracker.record_hints(pid, Some(&parsed_windows));
            tracker.record_before(pid, Some(&parsed_windows));
            for b in inner
                .bound
                .iter_mut()
                .filter(|((t, _), b)| t == &ctx.thread && b.pid == pid)
                .map(|(_, b)| b)
            {
                b.bound_windows = Some(parsed_windows.clone());
                b.bound_in_cell_id = Some(ctx.cell_id.clone());
            }
        }
        if let Ok(pid32) = u32::try_from(pid) {
            self.record_live_target(super::live_frames::LiveTargetInfo {
                thread_id: ctx.thread.clone(),
                pid: pid32,
                window_id: requested,
                app_id: app_id.clone(),
                bundle_id: row_bundle,
                app_name,
                window_title,
                updated_at_ms: now_ms(),
            });
        }
        self.activity_handle().touch_session(&ctx.thread);
        self.bind_overlay_target(ctx, requested, pid, &app_id, None);
        if let Some(driver) = inner.driver.as_ref() {
            let label = self.overlay_cursor_label(&ctx.thread, &app_id);
            self.show_overlay_for_with_point(
                driver,
                Some(&ctx.thread),
                Some(ctx.run_id.as_str()),
                requested,
                pid,
                &app_id,
                "thinking",
                None,
                None,
                Some(&label),
            );
        }
        let mut value = match value {
            Value::Object(map) => map,
            other => Map::from_iter([("window".to_owned(), other)]),
        };
        value.insert("binding".into(), json!({"pid": pid, "windowId": requested}));
        Ok(AppReply {
            value: Value::Object(value),
            effect: Effect::NotSent,
            image: None,
        })
    }

    async fn observe(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
        capture: bool,
    ) -> Result<AppReply, AppError> {
        let (app, target_pid, target_window_id) = {
            let bound = Self::bound_window(inner, ctx)?;
            (
                bound
                    .bundle_id
                    .clone()
                    .unwrap_or_else(|| bound.app_id.clone()),
                bound.pid,
                bound.window_id,
            )
        };
        self.approved(inner, ctx, &app).await?;
        self.activity_handle().touch_session(&ctx.thread);
        // Promote the admitted target window before driver dispatch (matching `input`) so live
        // preview cards immediately follow window switches even while the driver call is pending
        // or if it later returns an error.
        if target_window_id > 0
            && let Ok(pid32) = u32::try_from(target_pid)
        {
            self.promote_live_target(&ctx.thread, pid32, target_window_id);
        }
        self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
            .await?;
        let generation = inner.generation;
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        if capture && args_map.get("cached_zoom") == Some(&Value::Bool(true)) {
            return self.cached_zoom(inner, ctx, args_map, generation).await;
        }
        let known_windows: Option<Vec<WindowEntry>> = inner
            .cell_trackers
            .get(&(ctx.thread.clone(), ctx.cell_id.clone()))
            .and_then(|t| t.hints(target_pid))
            .map(<[WindowEntry]>::to_vec)
            .or_else(|| {
                Self::bound_key(ctx)
                    .and_then(|k| inner.bound.get(&k))
                    .and_then(|b| b.bound_windows.clone())
            })
            .or_else(|| {
                inner
                    .bound_windows_cache
                    .get(&(ctx.thread.clone(), target_pid))
                    .map(|(_, w)| w.clone())
            });
        let Inner {
            driver,
            bound,
            observations,
            epoch,
            ..
        } = inner;
        let Some(driver) = driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        let key = Self::bound_key(ctx).expect("bound above");
        let bound = bound.get_mut(&key).expect("bound above");
        let (overlay_pid, overlay_window_id) = (bound.pid, bound.window_id);
        let bound_bundle_id = bound.bundle_id.clone();
        if bound.connection_generation != generation {
            bound.connection_generation = generation;
        }
        let mask_policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env())
            .with_allowed_pids(u32::try_from(overlay_pid).ok());
        if capture {
            match evaluate_capture_privacy(
                &mask_policy,
                overlay_pid,
                bound_bundle_id.as_deref(),
                None,
                self.is_secure_input_active(),
            ) {
                CapturePrivacyVerdict::Allowed => {}
                CapturePrivacyVerdict::Refused {
                    code: "appNotApproved",
                    ..
                } => {
                    self.suppress_overlay_for_privacy("app_excluded");
                    return Err(not_sent(
                        "app_excluded",
                        "This window is excluded from screen capture by privacy mask policy.",
                        "Capture only approved, non-excluded application windows.",
                    ));
                }
                CapturePrivacyVerdict::Refused { .. } => {
                    self.suppress_overlay_for_privacy("secure_input");
                    return Err(secure_refusal());
                }
            }
        }
        let restore_cursor =
            capture && !driver.helper_owns_overlay() && self.cursor_config().effective_enabled();
        let mut watch = capture.then(|| self.start_secure_watch());
        let call = ObserveCall {
            capture,
            call_id: ctx.call_id,
            cell_id: ctx.cell_id.clone(),
            deadline_ms: deadline_ms(ctx.deadline),
            tree_bytes: ctx.limits.tree_bytes as usize,
            return_bytes: ctx.limits.return_bytes as usize,
            jpeg: true,
            model_fit: false,
        };
        let empty = Map::new();
        let args = args.as_object().unwrap_or(&empty);
        let mut deps = ObserveDeps {
            observations: observations.entry(ctx.thread.clone()).or_default(),
            known_windows: known_windows.as_deref(),
            epoch,
        };
        // Restored only after the capture settled and its picture passed the privacy check.
        let mut capture_overlay: Option<CaptureOverlayGuard> = None;
        let capture_safety_generation = self.pause().safety_generation();
        let observe_result = if capture {
            let target_id =
                self.bind_overlay_target(ctx, overlay_window_id, overlay_pid, &app, Some(&*bound));
            // Confirm BOTH the native helper fd 3 overlay (v1 ComputerUseCaptureHide.ts:8-31;
            // ScreenCaptureKit ignores window sharing flags) and the driver cursor are hidden
            // BEFORE every screenshot. Enqueue the fd 3 capture hide while holding
            // `overlay_bridge` so no concurrent settings redraw or phase event can overtake it.
            let (mut capture_guard, hide_wait, hide_cmd) = CaptureOverlayGuard::enter_and_enqueue(
                self.overlay_bridge.clone(),
                self.active_kill.clone(),
                self.capture_cancel_dirty.clone(),
                driver,
            );
            let configured_hide_timeout = *self
                .overlay_hide_ack_timeout
                .read()
                .unwrap_or_else(|e| e.into_inner());
            let hide_timeout = configured_hide_timeout.min(
                ctx.deadline
                    .saturating_duration_since(tokio::time::Instant::now()),
            );
            let mut hide_outcome = hide_wait.wait(hide_timeout).await;
            if !matches!(
                hide_outcome,
                OverlayHideOutcome::NoChannel | OverlayHideOutcome::Confirmed
            ) {
                if !matches!(hide_outcome, OverlayHideOutcome::ChannelClosed) {
                    let retry_timeout = configured_hide_timeout.min(
                        ctx.deadline
                            .saturating_duration_since(tokio::time::Instant::now()),
                    );
                    if !retry_timeout.is_zero() {
                        hide_outcome = driver.send_overlay_and_wait(hide_cmd, retry_timeout).await;
                    }
                }
                if !matches!(
                    hide_outcome,
                    OverlayHideOutcome::NoChannel | OverlayHideOutcome::Confirmed
                ) {
                    capture_guard.abort_hide_unconfirmed();
                    tracing::warn!(
                        target: "goat2_host::cua::engine",
                        outcome = ?hide_outcome,
                        "refusing screenshot capture: native helper overlay hide was not confirmed"
                    );
                    if matches!(hide_outcome, OverlayHideOutcome::ChannelClosed)
                        || inner
                            .driver
                            .as_ref()
                            .is_some_and(CuaDriver::is_connection_lost)
                    {
                        self.handle_driver_drop_locked(inner).await;
                    }
                    return Err(super::cursor_sync::cursor_hide_unconfirmed_error());
                }
            }
            capture_guard.mark_hide_confirmed();
            // Paused only once the helper confirmed the hide, so a refused capture leaves the
            // agent cursor where it was.
            self.pause_cursor_target_by_key(&key, CursorHideReason::Capture);
            capture_guard.mark_capture_started();
            let mut evict_bound = false;
            let session = host_cursor_session_for_generation(generation);
            let via = ObserveVia::new(self, driver, session.clone());
            let captured = capture_with_hidden_cursor_for(
                driver,
                &session,
                restore_cursor,
                ctx.deadline,
                || async {
                    run_observe(&via, &mut deps, bound, &call, args)
                        .await
                        .map_err(|error| {
                            if error.evict_target {
                                deps.observations.evict_target(&key.1);
                                evict_bound = true;
                            }
                            app_error(&error.error)
                        })
                },
            )
            .await;
            let (timed_out, settled, session_revived, session_dead_unrevived) = via.snapshot();
            ObserveVia::apply_stats(inner, timed_out, settled);
            if session_revived {
                inner.session_recycle_pending = false;
                inner.cursor_synced = None;
            }
            match captured {
                Ok(outcome) => {
                    if !outcome.restore_ok {
                        inner.cursor_synced = None;
                    }
                    if outcome.restore_transport_lost
                        || inner
                            .driver
                            .as_ref()
                            .is_some_and(CuaDriver::is_connection_lost)
                    {
                        capture_guard.disarm_without_restore();
                        self.handle_driver_drop_locked(inner).await;
                    } else {
                        // Restore waits for SecureWatch + evaluate_capture_privacy below.
                        capture_overlay = Some(capture_guard);
                    }
                    Ok(outcome.value)
                }
                Err(capture_err) => {
                    if !capture_err.restore_ok {
                        inner.cursor_synced = None;
                    }
                    let _ = watch
                        .take()
                        .map(|w| w.finish(|| self.is_secure_input_active()));
                    if evict_bound {
                        if let Some(removed) =
                            inner.drop_bound_target(&ctx.thread, &key.1, "invalidated")
                            && let Ok(pid32) = u32::try_from(removed.pid)
                        {
                            self.remove_live_target(&ctx.thread, pid32, removed.window_id);
                        }
                        let mut bridge = self
                            .overlay_bridge
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let mut hide_cmd = bridge.unbind_target(&ctx.thread, &target_id);
                        let win_key = format!("window:{overlay_window_id}");
                        if win_key != target_id {
                            let next = bridge.unbind_target(&ctx.thread, &win_key);
                            hide_cmd = hide_cmd.or(next);
                        }
                        if key.1 != target_id && key.1 != win_key {
                            let next = bridge.unbind_target(&ctx.thread, &key.1);
                            hide_cmd = hide_cmd.or(next);
                        }
                        if let Some(cmd) = hide_cmd {
                            self.send_active_overlay(cmd);
                        }
                    }
                    if capture_err.transport_lost
                        || inner
                            .driver
                            .as_ref()
                            .is_some_and(CuaDriver::is_connection_lost)
                    {
                        capture_guard.suppress("capture_error");
                        self.handle_driver_drop_locked(inner).await;
                        if inner.unconfirmed_stop_fence {
                            self.capture_cancel_dirty
                                .store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                    } else if session_dead_unrevived {
                        capture_guard.suppress("capture_error");
                        let _ = self
                            .apply_unrevived_session_dead_locked(inner, Some(&ctx.thread))
                            .await;
                    } else if capture_err.session_dead {
                        capture_guard.suppress("capture_error");
                        let dead_env = json!({
                            "result": {
                                "isError": true,
                                "structuredContent": {"code": "session_ended"}
                            }
                        });
                        let _ = self
                            .recover_dead_session_locked(
                                inner,
                                &dead_env,
                                Some(&ctx.thread),
                                ctx.deadline,
                            )
                            .await;
                    } else {
                        // Capture errored before evaluate_capture_privacy returned Allowed;
                        // never resurrect the overlay, and mark the driver dirty when the
                        // capture outcome may still be unsettled so the next call recycles it.
                        if !evict_bound {
                            self.capture_cancel_dirty
                                .store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                        capture_guard.suppress("capture_error");
                    }
                    return Err(capture_err.error);
                }
            }
        } else {
            let target_id =
                self.bind_overlay_target(ctx, overlay_window_id, overlay_pid, &app, Some(&*bound));
            if !self
                .overlay_hub_wired
                .load(std::sync::atomic::Ordering::Acquire)
            {
                self.show_overlay_for_with_point(
                    driver,
                    Some(&ctx.thread),
                    Some(ctx.run_id.as_str()),
                    overlay_window_id,
                    overlay_pid,
                    &app,
                    "thinking",
                    None,
                    None,
                    None,
                );
            }
            let session = host_cursor_session_for_generation(generation);
            let via = ObserveVia::new(self, driver, session);
            let res = run_observe(&via, &mut deps, bound, &call, args).await;
            let (timed_out, settled, session_revived, session_dead_unrevived) = via.snapshot();
            ObserveVia::apply_stats(inner, timed_out, settled);
            if session_revived {
                inner.session_recycle_pending = false;
                inner.cursor_synced = None;
            }
            if session_dead_unrevived {
                let _ = self
                    .apply_unrevived_session_dead_locked(inner, Some(&ctx.thread))
                    .await;
            }
            if let Err(error) = &res
                && error.evict_target
            {
                if let Some(removed) = inner.drop_bound_target(&ctx.thread, &key.1, "invalidated")
                    && let Ok(pid32) = u32::try_from(removed.pid)
                {
                    self.remove_live_target(&ctx.thread, pid32, removed.window_id);
                }
                self.hide_cursor_target_by_key(&key, CursorHideReason::Ended);
                let mut bridge = self
                    .overlay_bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let mut hide_cmd = bridge.unbind_target(&ctx.thread, &target_id);
                let win_key = format!("window:{overlay_window_id}");
                if win_key != target_id {
                    let next = bridge.unbind_target(&ctx.thread, &win_key);
                    hide_cmd = hide_cmd.or(next);
                }
                if key.1 != target_id && key.1 != win_key {
                    let next = bridge.unbind_target(&ctx.thread, &key.1);
                    hide_cmd = hide_cmd.or(next);
                }
                if let Some(cmd) = hide_cmd {
                    self.send_active_overlay(cmd);
                }
            }
            if let Some(live_driver) = inner.driver.as_ref() {
                self.flush_daemon_cursor_forgets(live_driver).await;
            }
            res
        };
        match observe_result {
            Ok(outcome) => {
                let mut value = outcome.value;
                let observed_title = outcome.window_title.clone().or_else(|| {
                    value
                        .get("window")
                        .and_then(|w| w.get("title"))
                        .or_else(|| value.get("title"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
                if let Ok(pid32) = u32::try_from(overlay_pid) {
                    if let Some(title) = observed_title.as_deref() {
                        self.update_live_target_title(&ctx.thread, pid32, overlay_window_id, title);
                    }
                    if let Some(rect) = inner.bound.get(&key).and_then(|b| {
                        b.window_bounds
                            .or(b.frames_basis)
                            .or_else(|| b.latest_screenshot.as_ref().map(|s| s.basis))
                    }) {
                        self.live_target_bounds
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert((ctx.thread.clone(), pid32, overlay_window_id), rect);
                    }
                }
                let shot_basis = inner.bound.get(&key).and_then(|b| {
                    b.latest_screenshot
                        .as_ref()
                        .map(|s| s.basis)
                        .or(b.window_bounds)
                        .or(b.frames_basis)
                });
                let mut focused_secure = false;
                let mut basis_unknown_with_secure = false;
                let mut redact_rects = if let Some(map) = value.as_object_mut() {
                    if capture {
                        let (reply_rects, reply_focused, reply_basis_unknown) =
                            extract_capture_reply_secure_state(map, shot_basis);
                        focused_secure |= reply_focused;
                        basis_unknown_with_secure |= reply_basis_unknown;
                        reply_rects
                    } else {
                        let _ = scrub_secure_elements_in_tree(map);
                        if has_focused_secure_element(map) {
                            focused_secure = true;
                        }
                        let mut rects = extract_secure_redact_rects(map);
                        for existing in extract_existing_redact_rects(map) {
                            push_unique_redact_rect(&mut rects, existing);
                        }
                        rects
                    }
                } else {
                    Vec::new()
                };
                if capture {
                    let (bound_rects, bound_focused, bound_basis_unknown) =
                        collect_bound_window_secure_state(inner.bound.get(&key), shot_basis);
                    focused_secure |= bound_focused;
                    basis_unknown_with_secure |= bound_basis_unknown;
                    for rect in bound_rects {
                        push_unique_redact_rect(&mut redact_rects, rect);
                    }
                }
                if !redact_rects.is_empty()
                    && let Some(map) = value.as_object_mut()
                {
                    map.insert("redactRects".into(), json!(redact_rects));
                }
                if !capture {
                    return Ok(AppReply {
                        value,
                        effect: Effect::NotSent,
                        image: None,
                    });
                }
                // No picture while secure input is on, sampled every 5 ms for the whole capture,
                // or when a secure/password field is focused or the window is private/excluded.
                let saw_secure = focused_secure
                    || watch
                        .take()
                        .is_none_or(|w| w.finish(|| self.is_secure_input_active()));
                match evaluate_capture_privacy(
                    &mask_policy,
                    overlay_pid,
                    bound_bundle_id.as_deref(),
                    observed_title.as_deref(),
                    saw_secure,
                ) {
                    CapturePrivacyVerdict::Allowed => {}
                    CapturePrivacyVerdict::Refused {
                        code: "appNotApproved",
                        ..
                    } => {
                        if let Some(guard) = capture_overlay.take() {
                            guard.suppress("app_excluded");
                        }
                        return Err(not_sent(
                            "app_excluded",
                            "This window is excluded from screen capture by privacy mask policy.",
                            "Capture only approved, non-excluded application windows.",
                        ));
                    }
                    CapturePrivacyVerdict::Refused { .. } => {
                        if let Some(guard) = capture_overlay.take() {
                            guard.suppress("secure_input");
                        }
                        return Err(secure_refusal());
                    }
                }
                let image = if let Some((picture, metadata)) = outcome.image.as_ref() {
                    let mime_type = crate::screen::app_port::APP_IMAGE_MIME_TYPES
                        .into_iter()
                        .find(|m| *m == picture.mime_type);
                    let decoded = mime_type.and_then(|mime| {
                        use base64::Engine as _;
                        base64::engine::general_purpose::STANDARD
                            .decode(&picture.data_base64)
                            .ok()
                            .map(|bytes| (mime, bytes))
                    });
                    if redact_rects.is_empty() && !basis_unknown_with_secure {
                        decoded.and_then(|(mime_type, bytes)| {
                            let image_ref = value.get("imageRef")?.as_str()?.to_owned();
                            Some(AppImage {
                                image_ref,
                                mime_type,
                                bytes,
                            })
                        })
                    } else {
                        // Server-side pixel blackout for every secure/password region; fail closed
                        // (drop image with structured refusal) on any decode/bounds/encode failure.
                        if basis_unknown_with_secure {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            return Err(redaction_failed_refusal("window_basis_unknown"));
                        }
                        let Some((mime_type, raw_bytes)) = decoded else {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            return Err(redaction_failed_refusal("invalid_image_payload"));
                        };
                        let Some(coord_space) = screenshot_redact_coord_space(metadata, shot_basis)
                        else {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            return Err(redaction_failed_refusal("missing_window_bounds"));
                        };
                        if picture.width == 0 || picture.height == 0 {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            return Err(redaction_failed_refusal("invalid_image_dimensions"));
                        }
                        let redacted_bytes = match redact_image_bytes(
                            &raw_bytes,
                            mime_type,
                            &redact_rects,
                            coord_space,
                            Some((picture.width, picture.height)),
                            DEFAULT_REDACT_MARGIN_PX,
                        ) {
                            Ok(bytes) => bytes,
                            Err(err) => {
                                tracing::warn!(
                                    target: "goat2_host::cua::engine",
                                    reason = err.reason_code(),
                                    "dropping screenshot: server-side pixel redaction failed"
                                );
                                if let Some(guard) = capture_overlay.take() {
                                    guard.suppress("redaction_failed");
                                }
                                return Err(redaction_failed_refusal(err.reason_code()));
                            }
                        };
                        let Some(image_ref) = value
                            .get("imageRef")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                        else {
                            if let Some(guard) = capture_overlay.take() {
                                guard.suppress("redaction_failed");
                            }
                            return Err(redaction_failed_refusal("missing_image_ref"));
                        };
                        Some(AppImage {
                            image_ref,
                            mime_type,
                            bytes: redacted_bytes,
                        })
                    }
                } else {
                    None
                };
                if let Some(guard) = capture_overlay.take() {
                    if let Some(reason) = self.capture_restore_blocker(capture_safety_generation) {
                        guard.suppress(reason);
                    } else if let Some(live_driver) = inner.driver.as_ref() {
                        let restored = guard.finish_and_send(|| self.cursor_config(), live_driver);
                        if !restored
                            && !self
                                .overlay_hub_wired
                                .load(std::sync::atomic::Ordering::Acquire)
                        {
                            self.show_overlay_for_with_point(
                                live_driver,
                                Some(&ctx.thread),
                                Some(ctx.run_id.as_str()),
                                overlay_window_id,
                                overlay_pid,
                                &app,
                                "thinking",
                                None,
                                None,
                                None,
                            );
                        }
                    } else {
                        guard.disarm_without_restore();
                    }
                }
                if image.is_none()
                    && let Some(map) = value.as_object_mut()
                {
                    map.remove("imageRef");
                }
                Ok(AppReply {
                    value,
                    effect: Effect::NotSent,
                    image,
                })
            }
            Err(error) => {
                if inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
                {
                    self.handle_driver_drop_locked(inner).await;
                }
                Err(app_error(&error.error))
            }
        }
    }

    /// Opt-in `0.73.1-goat.2` cached zoom path (`zoom` with `cached_zoom: true`).
    ///
    /// Fails closed with `screenshot_required` (`Effect::NotSent`) if the bound window has no
    /// screenshot at the current `connection_generation` or if the driver reports cache eviction /
    /// resize, without ever substituting a stale frame.
    async fn cached_zoom(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Map<String, Value>,
        generation: u64,
    ) -> Result<AppReply, AppError> {
        let key = Self::bound_key(ctx).ok_or_else(|| {
            not_sent(
                "stale_reference",
                "The target is not bound on this host.",
                "Bind the window again with screen.app(...).",
            )
        })?;
        let (pid, window_id, bundle_id, source_snapshot_id, shot_basis, fresh_frame) = {
            let Some(bound) = inner.bound.get(&key) else {
                return Err(not_sent(
                    "stale_reference",
                    "The target is not bound on this host.",
                    "Bind the window again with screen.app(...).",
                ));
            };
            let fresh =
                bound.connection_generation == generation && bound.latest_screenshot.is_some();
            let shot_basis = bound
                .latest_screenshot
                .as_ref()
                .map(|s| s.basis)
                .or(bound.window_bounds)
                .or(bound.frames_basis);
            (
                bound.pid,
                bound.window_id,
                bound.bundle_id.clone(),
                bound.snapshot_id.clone(),
                shot_basis,
                fresh,
            )
        };
        let mask_policy = DisplayMaskPolicy::default_security(is_private_mode_enabled_from_env())
            .with_allowed_pids(u32::try_from(pid).ok());
        let (bound_secure_rects, bound_focused_secure, bound_basis_unknown) =
            collect_bound_window_secure_state(inner.bound.get(&key), shot_basis);
        match evaluate_capture_privacy(
            &mask_policy,
            pid,
            bundle_id.as_deref(),
            None,
            bound_focused_secure || self.is_secure_input_active(),
        ) {
            CapturePrivacyVerdict::Allowed => {}
            CapturePrivacyVerdict::Refused {
                code: "appNotApproved",
                ..
            } => {
                self.suppress_overlay_for_privacy("app_excluded");
                return Err(not_sent(
                    "app_excluded",
                    "This window is excluded from screen capture by privacy mask policy.",
                    "Capture only approved, non-excluded application windows.",
                ));
            }
            CapturePrivacyVerdict::Refused { .. } => {
                self.suppress_overlay_for_privacy("secure_input");
                return Err(secure_refusal());
            }
        }
        if !bound_secure_rects.is_empty() || bound_basis_unknown {
            // Driver's cached backing frame is unredacted; refuse cached_zoom fail-closed rather
            // than returning an unredacted crop over a window containing secure fields.
            return Err(redaction_failed_refusal("cached_zoom_secure_window"));
        }
        if !fresh_frame {
            return Err(not_sent(
                "screenshot_required",
                "Screenshot required",
                "No cached backing frame matches this window; take a fresh screenshot before zooming or acting on pixels.",
            ));
        }
        let region_coords = if let Some(region) = args.get("region").and_then(Value::as_object) {
            let x = region.get("x").and_then(Value::as_f64);
            let y = region.get("y").and_then(Value::as_f64);
            let w = region
                .get("w")
                .or_else(|| region.get("width"))
                .and_then(Value::as_f64);
            let h = region
                .get("h")
                .or_else(|| region.get("height"))
                .and_then(Value::as_f64);
            match (x, y, w, h) {
                (Some(x), Some(y), Some(w), Some(h))
                    if x.is_finite()
                        && y.is_finite()
                        && w.is_finite()
                        && h.is_finite()
                        && w > 0.0
                        && h > 0.0 =>
                {
                    Some((x, y, x + w, y + h))
                }
                _ => None,
            }
        } else {
            let x1 = args.get("x1").and_then(Value::as_f64);
            let y1 = args.get("y1").and_then(Value::as_f64);
            let x2 = args.get("x2").and_then(Value::as_f64);
            let y2 = args.get("y2").and_then(Value::as_f64);
            match (x1, y1, x2, y2) {
                (Some(x1), Some(y1), Some(x2), Some(y2))
                    if x1.is_finite()
                        && y1.is_finite()
                        && x2.is_finite()
                        && y2.is_finite()
                        && x2 > x1
                        && y2 > y1 =>
                {
                    Some((x1, y1, x2, y2))
                }
                _ => None,
            }
        };
        let Some((x1, y1, x2, y2)) = region_coords else {
            return Err(not_sent(
                "invalid_argument",
                "cached_zoom requires finite x1/y1/x2/y2 (or region {x, y, w, h}).",
                "Pass a valid crop rectangle with cached_zoom: true.",
            ));
        };
        let mut zoom_args = json!({
            "pid": pid,
            "window_id": window_id,
            "x1": x1,
            "y1": y1,
            "x2": x2,
            "y2": y2,
            "cached_zoom": true,
        });
        if let (Some(map), Some(snap)) = (zoom_args.as_object_mut(), source_snapshot_id) {
            map.insert("source_snapshot_id".into(), json!(snap));
        }
        let session = host_cursor_session_for_generation(inner.generation);
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        let forwarded = with_cursor_session_for(zoom_args, &session);
        let mut reply = driver
            .call_envelope("zoom", forwarded.clone(), ctx.deadline)
            .await;
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome(inner, &reply.envelope);
        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped
            && self
                .recover_dead_session_locked(
                    inner,
                    &reply.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            reply = live_driver
                .call_envelope("zoom", forwarded.clone(), ctx.deadline)
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
            Self::record_driver_call_outcome(inner, &reply.envelope);
            if is_driver_connection_lost(&reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
        }
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(error) = driver_error(&reply.envelope, Some("zoom"), Some(&forwarded)) {
            return Err(app_error(&error));
        }
        let mut value = driver_value(&reply.envelope)
            .cloned()
            .unwrap_or_else(|| json!({}));
        let image = reply.images.first().and_then(|picture| {
            let mime_type = crate::screen::app_port::APP_IMAGE_MIME_TYPES
                .into_iter()
                .find(|m| *m == picture.mime_type)?;
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&picture.data_base64)
                .ok()?;
            let image_ref = format!("zoom-{}-{}", ctx.cell_id, ctx.call_id);
            if let Some(map) = value.as_object_mut() {
                map.insert("imageRef".into(), json!(image_ref));
                map.insert("cached_zoom".into(), json!(true));
            }
            Some(AppImage {
                image_ref,
                mime_type,
                bytes,
            })
        });
        Ok(AppReply {
            value,
            effect: Effect::NotSent,
            image,
        })
    }

    async fn input(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        tool: &'static str,
        args: &Value,
        batch_info: Option<(u64, u64)>,
    ) -> Result<AppReply, AppError> {
        let grouped = batch_info.is_some_and(|(_, size)| size > 1);
        let is_batch_end = batch_info.is_some_and(|(idx, size)| size > 1 && idx + 1 >= size);
        let (app, target_pid, target_window_id) = {
            let bound = Self::bound_window(inner, ctx)?;
            (
                bound
                    .bundle_id
                    .clone()
                    .unwrap_or_else(|| bound.app_id.clone()),
                bound.pid,
                bound.window_id,
            )
        };
        self.approved(inner, ctx, &app).await?;
        self.activity_handle().touch_session(&ctx.thread);
        // Promote the admitted target window before driver dispatch (matching `input`) so live
        // preview cards immediately follow window switches even while the driver call is pending
        // or if it later returns an error.
        if target_window_id > 0
            && let Ok(pid32) = u32::try_from(target_pid)
        {
            self.promote_live_target(&ctx.thread, pid32, target_window_id);
        }
        self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
            .await?;
        let key = Self::bound_key(ctx).expect("bound above");
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        let verify = args_map.get("verify") == Some(&Value::Bool(true));
        let wants_foreground = tool == "bring_to_front" || requests_foreground_delivery(args_map);
        let foreground_granted = if wants_foreground {
            let run_key = (ctx.thread.clone(), ctx.run_id.clone());
            !inner.foreground_ended.contains(&run_key)
                && (self.desk.foreground_allowed(&ctx.thread, &ctx.run_id).await
                    || (self.desk.person_started(&ctx.thread, &ctx.run_id).await
                        && self.desk.full_access(&ctx.thread).await))
        } else {
            false
        };
        if wants_foreground && !foreground_granted {
            return Err(not_sent(
                "foreground_not_approved",
                "Foreground control is not approved for this run.",
                "Request foreground approval with computer_use.request({ foreground: true }) first.",
            ));
        }
        let settle_opts = WindowSettleOptions::from_args(args_map).or_else(|| {
            (tool == "bring_to_front"
                && args_map.get("settle") != Some(&Value::Bool(false))
                && args_map.get("fast") != Some(&Value::Bool(true)))
            .then_some(WindowSettleOptions {
                quiet_ms: super::desktop::settle::DEFAULT_SETTLE_QUIET_MS,
                timeout_ms: super::desktop::settle::DEFAULT_SETTLE_TIMEOUT_MS,
            })
        });
        let tracker_key = (ctx.thread.clone(), ctx.cell_id.clone());
        let (
            bound_pid,
            bound_window_id,
            full_rows_baseline,
            prepared,
            forwarded,
            window_point,
            clear_clicked,
        ) = {
            if inner.cell_trackers.len() >= 256 && !inner.cell_trackers.contains_key(&tracker_key) {
                inner.cell_trackers.clear();
            }
            let driver_version = inner
                .driver
                .as_ref()
                .map_or(super::pin::DRIVER_VERSION, CuaDriver::version)
                .to_owned();
            let strict_guards = self.strict_input_guards();
            let (normalized_args, forwarding_opts) =
                normalize_input_forwarding(tool, args_map).map_err(|e| app_error(&e))?;
            let Inner {
                bound: bound_map,
                observations: obs_map,
                cell_trackers,
                generation,
                ..
            } = inner;
            let observations = obs_map.entry(ctx.thread.clone()).or_default();
            let tracker = cell_trackers.entry(tracker_key.clone()).or_default();
            // Resolves the driver token behind an element ref of the bound window's latest
            // observation; a ref of another target or surface generation resolves to nothing.
            let resolve = |el: &Map<String, Value>, b: &BoundWindow| {
                let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                let element = super::desktop::observations::ElementRef {
                    id: text("id"),
                    target_id: text("targetId"),
                    observation_id: text("observationId"),
                    surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                };
                if element.target_id != b.target_id || element.surface_generation != b.epoch {
                    return None;
                }
                observations
                    .index
                    .resolve_element(&element)
                    .map(str::to_owned)
            };
            let bound = bound_map.get_mut(&key).expect("bound above");
            bound.apply_input_guard_policy(Some(strict_guards));
            let has_coordinate_args = [
                "x",
                "y",
                "point",
                "window_point",
                "from_x",
                "from_y",
                "to_x",
                "to_y",
                "fromEnd",
                "toEnd",
                "regionId",
                "window_basis",
            ]
            .iter()
            .any(|k| args_map.contains_key(*k));
            if has_coordinate_args
                && bound.connection_generation != 0
                && bound.connection_generation != *generation
            {
                return Err(not_sent(
                    "stale_reference",
                    "The target or element is from an older read.",
                    "Observe the window again and use the new references.",
                ));
            }
            super::desktop::browser_surface::guard(bound, tool, args_map, &resolve)?;
            let (bound_pid, bound_window_id) = (bound.pid, bound.window_id);
            let full_rows_baseline = bound
                .full_rows
                .as_ref()
                .filter(|rows| !rows.is_empty())
                .map(|rows| TreeBaseline {
                    rows: rows.clone(),
                    window_id: bound_window_id,
                    connection_generation: generation.to_string(),
                });
            let prepared = prepare_desktop_input(
                tool,
                &normalized_args,
                bound,
                &resolve,
                Some(tracker),
                driver_versions_for_input(&driver_version),
            )
            .map_err(|e| app_error(&e))?;
            let mut forwarded = if cfg!(target_os = "macos") {
                without_window_watch(tool, &prepared.forwarded, args_map)
            } else {
                prepared.forwarded.clone()
            };
            apply_input_forwarding(tool, &forwarding_opts, &mut forwarded);
            apply_foreground_delivery(tool, &mut forwarded, args_map, foreground_granted);
            let window_point = {
                let bound_ref: &BoundWindow = bound;
                let token_of = |el: &Map<String, Value>| resolve(el, bound_ref);
                let state = pointer_state_for(bound_ref, cfg!(target_os = "macos"), &token_of);
                let ptr = apply_desktop_pointer_args(tool, args_map, &mut forwarded, &state)
                    .map_err(|e| app_error(&e))?;
                ptr.window_point.or_else(|| {
                    if tool == "drag"
                        && forwarded.get("coordinate_space").and_then(Value::as_str)
                            == Some("window_points")
                    {
                        let tx = forwarded.get("to_x").and_then(Value::as_f64)?;
                        let ty = forwarded.get("to_y").and_then(Value::as_f64)?;
                        (tx.is_finite() && ty.is_finite()).then_some((tx, ty))
                    } else {
                        None
                    }
                })
            };
            if let Some(clicked) = prepared.admission.clicked_table_cell.clone() {
                bound.last_clicked_table_cell = Some(clicked);
            }
            let clear_clicked = prepared.admission.clear_clicked_table_cell;
            (
                bound_pid,
                bound_window_id,
                full_rows_baseline,
                prepared,
                forwarded,
                window_point,
                clear_clicked,
            )
        };
        let _ = &prepared;
        // For `verify: true` inputs, establish a pre-input window baseline on the cell tracker.
        let before_windows: Option<Vec<WindowEntry>> = if verify {
            let existing = inner
                .cell_trackers
                .get(&tracker_key)
                .and_then(|t| t.latest(bound_pid).or_else(|| t.hints(bound_pid)))
                .map(<[WindowEntry]>::to_vec)
                .or_else(|| inner.bound.get(&key).and_then(|b| b.bound_windows.clone()));
            let list = if let Some(known) = existing {
                Some(known)
            } else if let Some(driver) = inner.driver.as_ref()
                && !driver.is_connection_lost()
            {
                let before_reply = driver
                    .call_envelope("list_windows", json!({"pid": bound_pid}), ctx.deadline)
                    .await;
                let person_stopped =
                    self.dispatch_embedded_daemon_signals(inner, &before_reply.envelope);
                Self::record_driver_call_outcome(inner, &before_reply.envelope);
                if person_stopped {
                    return Err(Self::emergency_stopped_error());
                }
                if driver_error(&before_reply.envelope, Some("list_windows"), None).is_none() {
                    parse_window_list(driver_value(&before_reply.envelope), bound_pid, None)
                } else {
                    None
                }
            } else {
                None
            };
            let tracker = inner.cell_tracker_mut(&ctx.thread, &ctx.cell_id);
            tracker.record_before(bound_pid, list.as_deref());
            list
        } else {
            None
        };
        let reply = match self
            .send_input(
                inner,
                ctx,
                &key,
                tool,
                Value::Object(forwarded),
                &app,
                window_point,
            )
            .await?
        {
            InputDispatch::Envelope(envelope) => envelope,
            InputDispatch::PassThroughRefusal(refused) => return Ok(refused),
        };
        let replied = driver_value(&reply);
        let focused = replied.is_some_and(focus_landed);
        if clear_clicked
            && focused
            && let Some(bound) = inner.bound.get_mut(&key)
        {
            bound.last_clicked_table_cell = None;
        }
        let mut result = driver_result(tool, &reply);
        let hit_close = hit_close_button(tool, result.value.as_ref());
        let mut verified_windows_report: Option<Value> = None;
        if verify
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
        {
            let after_reply = driver
                .call_envelope("list_windows", json!({"pid": bound_pid}), ctx.deadline)
                .await;
            let person_stopped =
                self.dispatch_embedded_daemon_signals(inner, &after_reply.envelope);
            Self::record_driver_call_outcome(inner, &after_reply.envelope);
            if person_stopped {
                return Err(AppError::new(
                    "stopped_by_person",
                    "A person stopped computer use.",
                    Effect::Unknown,
                ));
            }
            let after_err = driver_error(&after_reply.envelope, Some("list_windows"), None);
            let after_windows = if after_err.is_none() {
                parse_window_list(driver_value(&after_reply.envelope), bound_pid, None)
            } else {
                None
            };
            let closure = if after_err.is_none() {
                i64::try_from(bound_pid).ok().map(|p| {
                    window_closure(driver_value(&after_reply.envelope), p, bound_window_id)
                })
            } else {
                None
            };
            inner
                .cell_tracker_mut(&ctx.thread, &ctx.cell_id)
                .record_after(
                    bound_pid,
                    before_windows.as_deref(),
                    after_windows.as_deref(),
                );
            if let Some(after) = after_windows.as_ref()
                && let Some(bound) = inner.bound.get_mut(&key)
            {
                bound.bound_windows = Some(after.clone());
            }
            let (win_report, win_evidence) = diff_input_windows(
                before_windows.as_deref(),
                after_windows.as_deref(),
                bound_window_id,
                closure.map(WindowClosure::as_str),
            );
            for ev in win_evidence {
                if !result.evidence.contains(&ev) {
                    result.evidence.push(ev);
                }
            }
            result.evidence.truncate(16);
            verified_windows_report = Some(win_report);
            if hit_close && closure != Some(WindowClosure::Closed) {
                result = without_unproven_close(tool, result);
            }
        } else if grouped || hit_close {
            result = without_unproven_close(tool, result);
        }
        // Wire `confirm_by_tree` for `SuspectedNoop` writes when a whole-tree baseline exists.
        if result.category == DispatchCategory::SuspectedNoop
            && let Some(baseline) = full_rows_baseline.as_ref()
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
        {
            let gen_str = inner.generation.to_string();
            let dl_ms = deadline_ms(ctx.deadline);
            let read_args = super::desktop::bound::build_desktop_read_args(
                bound_pid,
                bound_window_id,
                false,
                false,
                false,
                super::desktop::observe_read::READ_BOUNDS[0],
                None,
                None,
            );
            let confirmed = confirm_by_tree(
                result,
                Some(baseline),
                || async {
                    let env = driver
                        .call_envelope("get_window_state", read_args, ctx.deadline)
                        .await;
                    if self.dispatch_embedded_daemon_signals_for_driver(driver, &env.envelope) {
                        return Err(fail("stopped_by_person", "Stopped computer use (Esc)."));
                    }
                    if let Some(err) = driver_error(&env.envelope, Some("get_window_state"), None) {
                        return Err(err);
                    }
                    let Some(state) = driver_value(&env.envelope).and_then(Value::as_object) else {
                        return Ok(None);
                    };
                    let parsed = parse_desktop_tree_state(state, false, None, false);
                    Ok(Some(TreeBaseline {
                        rows: parsed.rows,
                        window_id: bound_window_id,
                        connection_generation: gen_str,
                    }))
                },
                dl_ms,
                now_ms(),
                hit_close,
            )
            .await
            .map_err(|e| app_error(&e))?;
            result = confirmed;
        }
        let mut out = input_reply_from_result(tool, &reply, result, window_point);
        if let (Some(map), Some(win_report)) = (out.value.as_object_mut(), verified_windows_report)
        {
            map.insert("windows".into(), win_report);
        }
        if (is_batch_end || verify)
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
            && inner.cell_trackers.contains_key(&tracker_key)
        {
            let via = DriverEvidenceVia {
                engine: self,
                driver,
            };
            let tracker_ref = inner.cell_trackers.get(&tracker_key);
            match finish_cell_tracker(&via, tracker_ref, verify, Some(deadline_ms(ctx.deadline)))
                .await
            {
                Ok(cell_outcome) => {
                    if let Some(map) = out.value.as_object_mut() {
                        if let Some(opened) = cell_outcome.windows_opened {
                            map.insert("windowsOpened".into(), Value::Array(opened));
                        }
                        if let Some(trunc) = cell_outcome.windows_opened_truncated {
                            map.insert("windowsOpenedTruncated".into(), json!(trunc));
                        }
                        if let Some(unver) = cell_outcome.windows_opened_unverified {
                            map.insert("windowsOpenedUnverified".into(), json!(unver));
                        }
                    }
                }
                Err(err) if err.code == "stopped_by_person" => {
                    return Err(AppError::new(
                        "stopped_by_person",
                        "A person stopped computer use.",
                        Effect::Unknown,
                    ));
                }
                Err(_) => {}
            }
            if is_batch_end {
                inner.cell_trackers.remove(&tracker_key);
            }
        }
        if let Some(opts) = settle_opts
            && !self.is_emergency_stopped()
            && !self.pause().is_paused()
            && let Some(driver) = inner.driver.as_ref()
            && !driver.is_connection_lost()
        {
            let settle_json = match wait_for_window_settle(
                &SettleVia {
                    engine: self,
                    driver,
                },
                bound_pid,
                bound_window_id,
                opts,
                deadline_ms(ctx.deadline),
            )
            .await
            {
                Ok(settled) => settled.to_json(),
                Err(err) if err.code == "stopped_by_person" => {
                    return Err(AppError::new(
                        "stopped_by_person",
                        "A person stopped computer use.",
                        Effect::Unknown,
                    ));
                }
                Err(err) => json!({
                    "settled": false,
                    "outcome": "pending",
                    "reason": err.code,
                    "observed_quiet_ms": 0,
                    "samples": 0,
                }),
            };
            if let Some(map) = out.value.as_object_mut() {
                map.insert("settle".into(), settle_json);
            }
        }
        Ok(out)
    }

    /// Launches an approved app through the pause and lease gates; with `bind: true` the window
    /// it opened is bound and the dispatcher mints the targetRef from the binding answered here.
    async fn launch(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let text = |k: &str| {
            args.get(k)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let bundle_id = text("bundle_id").or_else(|| text("bundleId"));
        let Some(bundle_id) = bundle_id else {
            return Err(not_sent(
                "invalid_argument",
                "launch_app needs the app's bundle_id here.",
                "Pass bundle_id (from screen.discover() or the app's bundle), then call again.",
            ));
        };
        self.approved(inner, ctx, &bundle_id).await?;
        self.driver_for_thread(inner, Some(&bundle_id), Some(&ctx.thread), ctx.deadline)
            .await?;
        let need = need_for("launch_app", args, Some(&bundle_id));
        let now = now_ms();
        self.gate(inner, ctx, &need, now).await?;
        self.activity_handle().touch_session(&ctx.thread);
        inner.leases.record_use(&ctx.thread, &need, now);
        self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.pause().is_paused() {
            return Err(Self::screen_paused_error());
        }
        for bound in inner.bound.values_mut() {
            bound.browser_surface.clear();
        }
        let session = host_cursor_session_for_generation(inner.generation);
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        let via = LaunchVia {
            engine: self,
            driver,
            generation: inner.generation,
            session,
            deadline: ctx.deadline,
            session_revived: std::sync::atomic::AtomicBool::new(false),
            session_dead_unrevived: std::sync::atomic::AtomicBool::new(false),
        };
        let mut bound_window = None;
        let platform = if cfg!(target_os = "macos") {
            "darwin"
        } else {
            std::env::consts::OS
        };
        let launch_res = super::desktop::launch::make_launch(
            &via,
            platform,
            &launch_args(&bundle_id, args),
            deadline_ms(ctx.deadline),
            |binding| {
                let value = json!({"pid": binding.pid, "windowId": binding.window_id});
                bound_window = Some(binding);
                value
            },
        )
        .await;
        let launch_revived = via
            .session_revived
            .load(std::sync::atomic::Ordering::Acquire);
        let launch_dead_unrevived = via
            .session_dead_unrevived
            .load(std::sync::atomic::Ordering::Acquire);
        if launch_revived {
            inner.session_recycle_pending = false;
            inner.cursor_synced = None;
        }
        let launched = match launch_res {
            Ok(launched) => launched,
            Err(e) => {
                if inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
                {
                    self.handle_driver_drop_locked(inner).await;
                } else if launch_dead_unrevived {
                    let _ = self
                        .apply_unrevived_session_dead_locked(inner, Some(&ctx.thread))
                        .await;
                }
                return Err(app_error(&e));
            }
        };
        if let Some(binding) = bound_window {
            // The approval covers this bundle only: a window of another app is never bound,
            // and the launch already happened, so the outcome is unknown.
            if binding
                .bundle_id
                .as_deref()
                .is_some_and(|b| !b.eq_ignore_ascii_case(&bundle_id))
            {
                return Err(AppError::new(
                    "app_mismatch",
                    "The launch opened a different app than the approved one.",
                    Effect::Unknown,
                )
                .with_next_step(
                    "Observe the screen; bind_app the approved app's window, or ask the person.",
                ));
            }
            let overlay_pid = binding.pid;
            let overlay_window_id = binding.window_id;
            let overlay_app = binding
                .bundle_id
                .clone()
                .unwrap_or_else(|| binding.app_id.clone());
            let live_app_id = binding.app_id.clone();
            let live_bundle_id = binding.bundle_id.clone();
            let live_app_name = binding.name.clone();
            let live_window_title = binding.window_title.clone();
            inner.bindings.insert(
                (ctx.thread.clone(), binding.pid, binding.window_id),
                (binding.app_id, binding.bundle_id),
            );
            if overlay_window_id > 0
                && let Ok(pid32) = u32::try_from(overlay_pid)
            {
                let launched_title = live_window_title.or_else(|| {
                    launched
                        .value
                        .as_ref()
                        .and_then(|v| {
                            v.get("window")
                                .and_then(|w| w.get("title"))
                                .or_else(|| v.get("title"))
                                .and_then(Value::as_str)
                        })
                        .map(str::to_owned)
                });
                let launched_app_name = live_app_name.or_else(|| {
                    launched
                        .value
                        .as_ref()
                        .and_then(|v| {
                            v.get("name")
                                .or_else(|| v.get("appName"))
                                .or_else(|| v.get("app_name"))
                                .or_else(|| v.get("window").and_then(|w| w.get("appName")))
                                .and_then(Value::as_str)
                        })
                        .map(str::to_owned)
                });
                self.record_live_target(super::live_frames::LiveTargetInfo {
                    thread_id: ctx.thread.clone(),
                    pid: pid32,
                    window_id: overlay_window_id,
                    app_id: live_app_id,
                    bundle_id: live_bundle_id,
                    app_name: launched_app_name,
                    window_title: launched_title,
                    updated_at_ms: now_ms(),
                });
            }
            self.activity_handle().touch_session(&ctx.thread);
            if overlay_window_id > 0 {
                self.bind_overlay_target(ctx, overlay_window_id, overlay_pid, &overlay_app, None);
                if let Some(driver) = inner.driver.as_ref() {
                    let label = self.overlay_cursor_label(&ctx.thread, &overlay_app);
                    self.show_overlay_for_with_point(
                        driver,
                        Some(&ctx.thread),
                        Some(ctx.run_id.as_str()),
                        overlay_window_id,
                        overlay_pid,
                        &overlay_app,
                        "thinking",
                        Some("launch_app"),
                        None,
                        Some(&label),
                    );
                }
            }
        }
        let effect = match launched.category {
            DispatchCategory::Refused => Effect::NotSent,
            DispatchCategory::Unverifiable => Effect::Unknown,
            _ => Effect::Started,
        };
        let mut value = match launched.value {
            Some(Value::Object(map)) => map,
            other => Map::from_iter([("result".to_owned(), other.unwrap_or(Value::Null))]),
        };
        if let Some(binding) = value.remove("targetRef") {
            value.insert("binding".into(), binding);
        }
        Ok(AppReply {
            value: Value::Object(value),
            effect,
            image: None,
        })
    }

    /// Validates the menu path and invokes it on the bound window through the input gates.
    async fn invoke_menu(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let (app, target_pid, target_window_id) = {
            let bound = Self::bound_window(inner, ctx)?;
            (
                bound
                    .bundle_id
                    .clone()
                    .unwrap_or_else(|| bound.app_id.clone()),
                bound.pid,
                bound.window_id,
            )
        };
        self.approved(inner, ctx, &app).await?;
        self.activity_handle().touch_session(&ctx.thread);
        // Promote the admitted target window before driver dispatch (matching `input`) so live
        // preview cards immediately follow window switches even while the driver call is pending
        // or if it later returns an error.
        if target_window_id > 0
            && let Ok(pid32) = u32::try_from(target_pid)
        {
            self.promote_live_target(&ctx.thread, pid32, target_window_id);
        }
        self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
            .await?;
        let key = Self::bound_key(ctx).expect("bound above");
        let empty = Map::new();
        let tracker_key = (ctx.thread.clone(), ctx.cell_id.clone());
        let (path, bound_pid, bound_window_id) = {
            if inner.cell_trackers.len() >= 256 && !inner.cell_trackers.contains_key(&tracker_key) {
                inner.cell_trackers.clear();
            }
            let strict_guards = self.strict_input_guards();
            let Inner {
                bound: bound_map,
                cell_trackers,
                ..
            } = inner;
            let bound = bound_map.get_mut(&key).expect("bound above");
            bound.apply_input_guard_policy(Some(strict_guards));
            let tracker = cell_trackers.entry(tracker_key).or_default();
            let path =
                validate_menu_input(args.as_object().unwrap_or(&empty), bound, Some(tracker))
                    .map_err(|e| app_error(&e))?;
            (path, bound.pid, bound.window_id)
        };
        // C2 (goat-cu #356): macOS windowless `invoke_menu` omits `window_id` when `window_id == 0`.
        let forwarded = if bound_window_id > 0 {
            json!({"pid": bound_pid, "window_id": bound_window_id, "path": path})
        } else {
            json!({"pid": bound_pid, "path": path})
        };
        let reply = match self
            .send_input(inner, ctx, &key, "invoke_menu", forwarded, &app, None)
            .await?
        {
            InputDispatch::Envelope(envelope) => envelope,
            InputDispatch::PassThroughRefusal(refused) => return Ok(refused),
        };
        Ok(input_reply("invoke_menu", &reply, None))
    }

    /// Evaluates the per-session 1x Screen Recording permission guide gate (`DF-703`) and builds
    /// a `computer_use_permission_missing` surface error naming the exact helper `CFBundleDisplayName`
    /// and authoritative bundle path. `details.showPermissionGuide` is `true` only on the first
    /// denied check in `session_id` until Screen Recording is granted or the session is reset.
    pub fn screen_recording_not_ready_error(
        &self,
        session_id: &str,
        display_name: &str,
        bundle_path: Option<&std::path::Path>,
    ) -> crate::api::SurfaceError {
        self.screen_recording_guide_gate
            .to_surface_error(session_id, display_name, bundle_path)
    }

    /// Clears per-session Screen Recording guide state when permission is granted or a session resets.
    pub fn reset_screen_recording_guide_session(&self, session_id: &str) {
        self.screen_recording_guide_gate.reset_session(session_id);
    }

    /// Resolves and verifies the helper computer use runs through right now.
    async fn helper(&self) -> Option<super::driver::HelperApp> {
        self.resolve_launch(super::driver::is_helper_busy())
            .await
            .and_then(|l| l.helper)
    }

    /// Prompts as the grants' owner when helper grants are missing: opens the person-only
    /// request, has the helper raise macOS prompts once per run, and rechecks until grants
    /// arrive (restarting the driver so the call continues) or the cell deadline expires.
    async fn wait_for_grants(&self, ctx: &AppCallCtx) -> Result<(), AppError> {
        use std::sync::atomic::Ordering;
        if !self.is_enabled() {
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        let Some(helper) = self.helper().await else {
            return Ok(());
        };
        let pending = || {
            not_sent(
                "computer_use_permission_pending",
                "Computer use is waiting for the person to allow it in System Settings.",
                "GOAT asked the person to allow computer use; end your turn and call again after they do.",
            )
        };
        let declined = || {
            self.declined
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert((ctx.thread.clone(), ctx.run_id.clone()));
            permission_declined()
        };
        let bundle_display_name = super::permissions::read_bundle_display_name(&helper.app)
            .unwrap_or_else(|| helper.display_name().to_owned());
        let sr_session = ctx.thread.as_str();
        let granted = || async {
            let _ = self.screen_recording_guide_gate.evaluate(
                sr_session,
                true,
                &bundle_display_name,
                Some(&helper.app),
            );
            self.grants_missing.store(false, Ordering::SeqCst);
            self.restart_driver.store(true, Ordering::SeqCst);
            *self.ready.lock().expect("ready cache") = None;
            self.desk.close_permissions(&ctx.thread, &ctx.run_id).await;
        };
        let reserve = Duration::from_millis(1500);
        let until = ctx.deadline.checked_sub(reserve).unwrap_or(ctx.deadline);
        let read = |prompt: bool| {
            let at = (tokio::time::Instant::now() + Duration::from_secs(8)).min(until);
            super::helper::probe_grants(&helper, prompt, at)
        };
        let first = match read(false).await {
            Ok(g) => {
                if let Some(avail) = g.input_monitoring {
                    self.update_escape_tap_available(avail);
                }
                g
            }
            Err(err) => {
                // Helper did not answer: NEVER falsely tell the user to re-grant already-granted
                // Accessibility or Screen Recording permissions.
                tracing::warn!(
                    target: "goat2_host::cua::engine",
                    "helper grants probe failed: {err}"
                );
                self.grants_missing.store(false, Ordering::SeqCst);
                *self.ready.lock().expect("ready cache") = None;
                return Err(Self::helper_unreachable_error());
            }
        };
        if first.complete() {
            granted().await;
            return Ok(());
        }
        if first.screen_recording {
            let _ = self.screen_recording_guide_gate.evaluate(
                sr_session,
                true,
                &bundle_display_name,
                Some(&helper.app),
            );
        }
        if self
            .desk
            .permissions_declined(&ctx.thread, &ctx.run_id)
            .await
        {
            return Err(declined());
        }
        let missing: Vec<&'static str> = [
            (!first.accessibility).then_some("accessibility"),
            (!first.screen_recording).then_some("screen_recording"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let _ = self
            .desk
            .ask_permissions(&ctx.thread, &ctx.run_id, helper.display_name(), &missing)
            .await;
        let mut sr_guide_allowed: Option<bool> = None;
        let mut eval_sr_guide = || -> bool {
            *sr_guide_allowed.get_or_insert_with(|| {
                let surface_err = self.screen_recording_not_ready_error(
                    sr_session,
                    &bundle_display_name,
                    Some(&helper.app),
                );
                let show = surface_err
                    .details
                    .as_ref()
                    .and_then(|d| d.get("showPermissionGuide"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                tracing::info!(
                    target: "goat2_host::cua::engine",
                    session = sr_session,
                    display_name = %bundle_display_name,
                    bundle_path = %helper.app.display(),
                    show_permission_guide = show,
                    "screen recording permission missing"
                );
                show
            })
        };
        let first_prompt = self
            .prompted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((ctx.thread.clone(), ctx.run_id.clone()));
        let only_screen_recording_missing = first.accessibility && !first.screen_recording;
        let mut last = Some(first);
        let should_raise_os_prompt = first_prompt
            && if only_screen_recording_missing {
                eval_sr_guide()
            } else {
                true
            };
        if should_raise_os_prompt && let Ok(g) = read(true).await {
            if let Some(avail) = g.input_monitoring {
                self.update_escape_tap_available(avail);
            }
            if g.screen_recording {
                let _ = self.screen_recording_guide_gate.evaluate(
                    sr_session,
                    true,
                    &bundle_display_name,
                    Some(&helper.app),
                );
            }
            let complete = g.complete();
            last = Some(g);
            if complete {
                granted().await;
                return Ok(());
            }
        }
        // The guide beside System Settings: one permission at a time, Accessibility first, then
        // Screen Recording once Accessibility is on; closed however the wait ends, the call's
        // future dropped included. A refused guide is not asked again during this wait, and the
        // Screen Recording guide is gated at most once per session (`DF-703`).
        let mut shown = self.guide.get().map(|guide| ShownGuide {
            guide: guide.clone(),
            id: None,
        });
        let mut showing: Option<&'static str> = None;
        let mut refused: HashSet<&'static str> = HashSet::new();
        let outcome = loop {
            if !self.is_enabled() {
                break Err(Self::disabled_error());
            }
            if self.is_emergency_stopped() {
                break Err(Self::emergency_stopped_error());
            }
            let want = match last.as_ref() {
                Some(g) if g.accessibility => "screen_recording",
                _ => "accessibility",
            };
            if let Some(guide) = shown.as_mut()
                && showing != Some(want)
                && !refused.contains(want)
            {
                let allow_show = if want == "screen_recording" {
                    eval_sr_guide()
                } else {
                    true
                };
                if !allow_show {
                    refused.insert(want);
                    if showing.take().is_some() {
                        guide.replace(None);
                    }
                } else {
                    let id = tokio::time::timeout_at(
                        until,
                        guide.guide.show(
                            &ctx.thread,
                            want,
                            &helper.app,
                            helper.display_name(),
                            until,
                        ),
                    )
                    .await
                    .ok()
                    .flatten();
                    if id.is_none() {
                        refused.insert(want);
                        if showing.take().is_some() {
                            guide.replace(None);
                        }
                    } else {
                        showing = Some(want);
                        guide.replace(id);
                    }
                }
            }
            if tokio::time::Instant::now() + Duration::from_secs(2) >= until {
                break Err(pending());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
            if !self.is_enabled() {
                break Err(Self::disabled_error());
            }
            if self.is_emergency_stopped() {
                break Err(Self::emergency_stopped_error());
            }
            if self
                .desk
                .permissions_declined(&ctx.thread, &ctx.run_id)
                .await
            {
                break Err(declined());
            }
            if let Ok(g) = read(false).await {
                if let Some(avail) = g.input_monitoring {
                    self.update_escape_tap_available(avail);
                }
                let complete = g.complete();
                last = Some(g);
                if complete {
                    granted().await;
                    break Ok(());
                }
            }
        };
        if let Some(guide) = shown.as_mut() {
            guide.replace(None);
        }
        outcome
    }

    /// The host-wide screen pause (poison-tolerant: a panicked holder leaves a usable state).
    fn pause(&self) -> std::sync::MutexGuard<'_, ScreenPause> {
        self.pause.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// While the host-wide pause holds, every app call (reads such as list_windows included) is
    /// refused screen_paused at once, nothing sent, and the thread's run gets one person-only
    /// "Paused, you used the screen" request; the person's Resume lifts the pause for every
    /// thread, and then this call goes on. v1 ComputerUseLeaseProxy.ts denies every method with
    /// waiting_for_human while paused, never letting it reach the driver.
    async fn hold_while_paused(&self, inner: &mut Inner, ctx: &AppCallCtx) -> Result<(), AppError> {
        let Some(at) = self.pause().paused_at() else {
            return Ok(());
        };
        inner.resume_cards.retain(|(card_at, _, _)| *card_at == at);
        let mut cards = inner.resume_cards.clone();
        if !cards
            .iter()
            .any(|(_, t, r)| t == &ctx.thread && r == &ctx.run_id)
        {
            cards.push((at, ctx.thread.clone(), ctx.run_id.clone()));
        }
        for (_, thread, run) in &cards {
            if self.desk.resumed(thread, run, at).await {
                self.pause().resume(now_ms());
                inner.resume_cards.clear();
                self.live_frames_signal.bump();
                self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                return Ok(());
            }
        }
        if self
            .desk
            .ask_resume(&ctx.thread, &ctx.run_id, at)
            .await
            .is_ok()
            && !inner
                .resume_cards
                .iter()
                .any(|(_, t, r)| t == &ctx.thread && r == &ctx.run_id)
        {
            inner
                .resume_cards
                .push((at, ctx.thread.clone(), ctx.run_id.clone()));
        }
        self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        self.pause_all_cursors(CursorHideReason::HumanInput);
        let mut bridge = self
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        bridge.clear_active_for_suppression();
        if let Some(driver) = inner.driver.as_ref() {
            driver.send_overlay(json!({"op": "hide", "reason": "human_input"}));
        }
        drop(bridge);
        Err(Self::screen_paused_error())
    }

    /// The gate before any app input: while the pause holds, the call is refused (see
    /// [CuaAppEngine::hold_while_paused]). Then
    /// another thread's lease refuses app_busy. An admitted input opens the judging window and
    /// starts the human-input monitor.
    async fn gate(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        need: &AppNeed,
        now: i64,
    ) -> Result<(), AppError> {
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if inner.unconfirmed_stop_fence && *need != AppNeed::None {
            self.pause_all_cursors(CursorHideReason::Ended);
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_active_for_suppression();
            hide_active_overlay_with_reason(&self.active_kill, "stop_unconfirmed");
            return Err(Self::driver_stop_unconfirmed_error());
        }
        let paused = Self::screen_paused_error;
        self.hold_while_paused(inner, ctx).await?;
        let mut verdict = {
            let pause = self.pause();
            admit(&pause, &inner.leases, &ctx.thread, need, now)
        };
        // A lease whose holder has no active run any more is released, its open spans end,
        // and the call is judged again.
        let mut released_stale_lease = false;
        while let Err(Refusal::Busy(busy)) = &verdict {
            if self.desk.run_active(&busy.holder).await {
                break;
            }
            let holder = busy.holder.clone();
            inner.leases.release_thread(&holder);
            released_stale_lease = true;
            self.pause().owner_ended(holder.as_str(), now_ms());
            self.hide_thread_cursors(&holder, CursorHideReason::Ended);
            self.activity_handle().clear_thread(&holder);
            verdict = {
                let pause = self.pause();
                admit(&pause, &inner.leases, &ctx.thread, need, now)
            };
        }
        if released_stale_lease {
            self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        }
        match verdict {
            Ok(()) => {}
            Err(Refusal::EmergencyStopped) => {
                self.pause_all_cursors(CursorHideReason::Ended);
                return Err(Self::emergency_stopped_error());
            }
            Err(Refusal::Paused) => {
                let paused_at = self.pause().paused_at();
                if let Some(at) = paused_at {
                    inner.resume_cards.retain(|(card_at, _, _)| *card_at == at);
                    if self
                        .desk
                        .ask_resume(&ctx.thread, &ctx.run_id, at)
                        .await
                        .is_ok()
                        && !inner
                            .resume_cards
                            .iter()
                            .any(|(_, t, r)| t == &ctx.thread && r == &ctx.run_id)
                    {
                        inner
                            .resume_cards
                            .push((at, ctx.thread.clone(), ctx.run_id.clone()));
                    }
                }
                self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
                self.pause_all_cursors(CursorHideReason::HumanInput);
                {
                    let mut bridge = self
                        .overlay_bridge
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    bridge.clear_active_for_suppression();
                    if let Some(driver) = inner.driver.as_ref() {
                        driver.send_overlay(json!({"op": "hide", "reason": "human_input"}));
                    }
                }
                return Err(paused());
            }
            Err(Refusal::Busy(_)) => {
                return Err(if *need == AppNeed::Every {
                    not_sent(
                        "app_busy",
                        "Another conversation is using the screen.",
                        "Wait for it to finish, then call again.",
                    )
                } else {
                    not_sent(
                        "app_busy",
                        "Another conversation is using this app.",
                        "Wait for it to finish, or work in another app.",
                    )
                });
            }
            Err(Refusal::Invalid) => {
                return Err(not_sent(
                    "invalid_target",
                    "The input's target is not valid.",
                    "Observe the window again and use its current references.",
                ));
            }
        }
        self.activity_handle()
            .touch_lease(&ctx.thread, now.saturating_add(APP_LEASE_IDLE_MS));
        self.ensure_input_monitor_locked(inner, false);
        Ok(())
    }

    fn ensure_input_monitor_locked(&self, inner: &mut Inner, for_live_control: bool) {
        // Avoid spawning a redundant host-side polling InputMonitor when the active helper already
        // streams native `humanInput` events over fd 3 (`DF-705`).
        if inner
            .driver
            .as_ref()
            .is_some_and(CuaDriver::helper_owns_overlay)
        {
            inner.monitor = None;
            return;
        }
        if (ORDINARY_INPUT_PAUSES || for_live_control) && inner.monitor.is_none() {
            let (pause, active) = (self.pause.clone(), self.active_until.clone());
            let cursor_phases = self.cursor_phases.clone();
            let active_cursor_targets = self.active_cursor_targets.clone();
            let active_kill = self.active_kill.clone();
            let overlay_bridge = self.overlay_bridge.clone();
            let live_control_state = self.live_control_state.clone();
            inner.monitor = super::human_input::InputMonitor::start(move |at, kind| {
                // Keep `ORDINARY_INPUT_PAUSES == false` semantics intact when no desktop live-view
                // takeover lease is held, while ALWAYS enforcing local human priority during takeover.
                if !ORDINARY_INPUT_PAUSES && !live_control_state.has_any_lease() {
                    return;
                }
                if record_monitored_human_input(
                    &pause,
                    &cursor_phases,
                    &active_cursor_targets,
                    &active,
                    &live_control_state,
                    MonitoredHumanEvent {
                        now: now_ms(),
                        at,
                        kind,
                    },
                ) {
                    let mut bridge = overlay_bridge.lock().unwrap_or_else(|e| e.into_inner());
                    bridge.clear_active_for_suppression();
                    hide_active_overlay_with_reason(&active_kill, "human_input");
                }
            });
            if inner.monitor.is_none() {
                tracing::warn!(target: "goat2_host::cua", "human-input monitor did not start");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_input_raw(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        tool: &'static str,
        forwarded: Value,
        app: &str,
        window_point: Option<(f64, f64)>,
    ) -> Result<Value, AppError> {
        let need = need_for(tool, &forwarded, Some(app));
        let now = now_ms();
        self.gate(inner, ctx, &need, now).await?;
        self.activity_handle().touch_session(&ctx.thread);
        inner.leases.record_use(&ctx.thread, &need, now);
        self.refresh_cursor_badge_locked(inner, ctx.deadline).await;
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.pause().is_paused() {
            self.pause_all_cursors(CursorHideReason::HumanInput);
            return Err(Self::screen_paused_error());
        }
        if inner.driver.is_none() {
            return Err(Self::driver_unavailable_error());
        }
        let _overlay_tool_guard = inner.bound.get(key).map(|b| {
            let target_id = self.bind_overlay_target(ctx, b.window_id, b.pid, app, Some(b));
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_target_tool(&ctx.thread, &target_id, Some(tool));
            OverlayToolGuard {
                bridge: self.overlay_bridge.clone(),
                thread: ctx.thread.clone(),
                target_id,
            }
        });
        // If `call()` deferred cursor tracking while the screen was paused and `gate()` just
        // resumed via human hand-back, start tracking now; if `call()` already tracked this
        // call key, `ScreenCursorPhases::track` returns an inert guard.
        let _resumed_cursor_guard = match (
            self.cursor_phases(),
            Self::app_cursor_target(ctx, inner.bound.get(key)),
        ) {
            (Some(phases), Some(target)) => {
                self.remember_cursor_target(&target);
                Some(phases.track(
                    &target,
                    CallKey::Text(format!("{}\u{0}{}", ctx.cell_id, ctx.call_id)),
                ))
            }
            _ => None,
        };
        if let Some(map) = forwarded.as_object() {
            let bound_ref = inner.bound.get(key);
            self.emit_cua_pointer(ctx, tool, map, window_point, bound_ref);
        }
        let hub_wired = self
            .overlay_hub_wired
            .load(std::sync::atomic::Ordering::Acquire);
        let fallback_last_point = if !hub_wired {
            let prior_point = _overlay_tool_guard.as_ref().and_then(|g| {
                self.overlay_bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .active_point_for(&ctx.thread, &g.target_id)
            });
            forwarded.as_object().and_then(|map| {
                cua_action_points(tool, map, window_point, inner.bound.get(key), prior_point)
                    .into_iter()
                    .last()
                    .map(|(pt, _)| pt)
            })
        } else {
            None
        };
        let fallback_cursor_label = if !hub_wired {
            Some(self.overlay_cursor_label(&ctx.thread, app))
        } else {
            None
        };
        let owner = ctx.thread.as_str().to_owned();
        let call_key = format!("{}:{}", ctx.cell_id, ctx.call_id);
        let kinds = super::input_log::input_kinds(tool, &forwarded);
        self.pause()
            .agent_input_started(&owner, &call_key, now, &kinds);
        // Ends the call's span however the call ends: answered, or its future dropped (Stop,
        // the cell's deadline), so an open span never covers a person's input afterwards.
        let span = CallSpan {
            pause: self.pause.clone(),
            owner,
            call: call_key,
        };
        if let Some(pid) = inner.bound.get(key).map(|b| b.pid) {
            for bound in inner.bound.values_mut().filter(|b| b.pid == pid) {
                bound.browser_surface.clear();
            }
        }
        let overlay_target = inner.bound.get_mut(key).and_then(|bound| {
            // Points stay stale from a restart; an input makes them stale otherwise.
            bound
                .points_stale
                .get_or_insert(super::desktop::target_points::PointsStale::Input);
            bound.needs_settle_before_capture = true;
            bound.input_driven_at = None;
            (bound.window_id > 0).then_some((bound.pid, bound.window_id))
        });
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        if let Some((pid, window_id)) = overlay_target
            && let Ok(pid32) = u32::try_from(pid)
        {
            self.promote_live_target(&ctx.thread, pid32, window_id);
        }
        let mut acting_guard = if !hub_wired && let Some((pid, window_id)) = overlay_target {
            let active_phase = if tool == "move_cursor" {
                "moving"
            } else {
                "acting"
            };
            self.show_overlay_for_with_point(
                driver,
                Some(&ctx.thread),
                Some(ctx.run_id.as_str()),
                window_id,
                pid,
                app,
                active_phase,
                Some(tool),
                fallback_last_point,
                fallback_cursor_label.as_deref(),
            );
            self.build_overlay_show_command_with_point(
                window_id,
                pid,
                app,
                "resting",
                None,
                fallback_last_point,
                fallback_cursor_label.as_deref(),
            )
            .map(|resting_command| OverlayActingGuard {
                armed: true,
                active_kill: self.active_kill.clone(),
                pause: self.pause.clone(),
                session_locked: self.session_locked.clone(),
                capture_cancel_dirty: self.capture_cancel_dirty.clone(),
                unconfirmed_stop_fenced: self.unconfirmed_stop_fenced.clone(),
                secure_input: self.secure_input_probe(),
                resting_command,
            })
        } else {
            None
        };
        let session = host_cursor_session_for_generation(inner.generation);
        let forwarded = with_cursor_session_for(forwarded, &session);
        if let Some(map) = forwarded.as_object() {
            self.emit_daemon_pointer_cursor(
                driver,
                ctx,
                tool,
                map,
                window_point,
                inner.bound.get(key),
                None,
            )
            .await;
        }
        let rpc_deadline =
            self.capped_input_rpc_deadline(tokio::time::Instant::now(), ctx.deadline, &forwarded);
        let mut reply = driver
            .call_envelope(tool, forwarded.clone(), rpc_deadline)
            .await;
        drop(span);
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome(inner, &reply.envelope);
        let mut driver_dropped = false;
        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            driver_dropped = true;
            if let Some(guard) = acting_guard.as_mut() {
                guard.disarm();
            }
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped && is_session_dead_envelope(&reply.envelope) {
            let outcome = self
                .recover_dead_session_locked(
                    inner,
                    &reply.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await;
            match outcome {
                SessionRecoveryOutcome::RevivedOnExistingTransport => {
                    if !driver_outcome_safety(Some(tool), &reply.envelope, Some(&forwarded))
                        .possible_commit
                        && let Some(live_driver) = inner.driver.as_ref()
                    {
                        let retry_deadline = self.capped_input_rpc_deadline(
                            tokio::time::Instant::now(),
                            ctx.deadline,
                            &forwarded,
                        );
                        reply = live_driver
                            .call_envelope(tool, forwarded.clone(), retry_deadline)
                            .await;
                        person_stopped =
                            self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
                        Self::record_driver_call_outcome(inner, &reply.envelope);
                        if is_driver_connection_lost(&reply.envelope)
                            || inner
                                .driver
                                .as_ref()
                                .is_some_and(CuaDriver::is_connection_lost)
                        {
                            driver_dropped = true;
                            if let Some(guard) = acting_guard.as_mut() {
                                guard.disarm();
                            }
                            self.handle_driver_drop_locked(inner).await;
                        }
                    }
                }
                SessionRecoveryOutcome::RecycledDriver => {
                    driver_dropped = true;
                    if let Some(guard) = acting_guard.as_mut() {
                        guard.disarm();
                    }
                }
                SessionRecoveryOutcome::DeferredRecycleInFlight
                | SessionRecoveryOutcome::NotSessionDead => {}
            }
        }
        if person_stopped && driver_error(&reply.envelope, Some(tool), Some(&forwarded)).is_none() {
            if let Some(guard) = acting_guard.as_mut() {
                guard.disarm();
            }
            drop(_resumed_cursor_guard);
            return Err(AppError::new(
                "stopped_by_person",
                "A person stopped computer use.",
                Effect::Unknown,
            ));
        }
        if !driver_dropped {
            if let Some(guard) = acting_guard.as_mut() {
                guard.disarm();
            }
            if let Some((pid, window_id)) = overlay_target
                && let Some(live_driver) = inner.driver.as_ref()
            {
                let suppression = self.current_overlay_suppression();
                if suppression.is_none() {
                    if let Some(map) = forwarded.as_object() {
                        self.emit_daemon_pointer_cursor(
                            live_driver,
                            ctx,
                            tool,
                            map,
                            window_point,
                            inner.bound.get(key),
                            Some(false),
                        )
                        .await;
                    }
                    if !hub_wired {
                        self.show_overlay_for_with_point(
                            live_driver,
                            Some(&ctx.thread),
                            Some(ctx.run_id.as_str()),
                            window_id,
                            pid,
                            app,
                            "resting",
                            None,
                            fallback_last_point,
                            fallback_cursor_label.as_deref(),
                        );
                    }
                } else {
                    self.flush_daemon_cursor_forgets(live_driver).await;
                    if self.is_session_locked() {
                        live_driver.send_overlay(json!({"op": "hide", "reason": "screen_locked"}));
                    } else if !self.is_emergency_stopped() && self.pause().is_paused() {
                        live_driver.send_overlay(json!({"op": "hide", "reason": "human_input"}));
                    } else if let Some(sup) = suppression
                        .filter(|sup| !matches!(sup, OverlaySuppression::EmergencyStopped))
                    {
                        live_driver
                            .send_overlay(json!({"op": "hide", "reason": sup.hide_reason()}));
                    } else {
                        live_driver.send_overlay(json!({"op": "hide"}));
                    }
                }
            }
        }
        if let Some(bound) = inner.bound.get_mut(key) {
            bound.input_driven_at = Some(now_ms());
        }
        drop(_resumed_cursor_guard);
        Ok(reply.envelope)
    }

    /// Dispatches one input through the gates. Tier 1 Hard-Block refusals (and any error where
    /// input may have started) return `Err(AppError)`; Tier 2 Pass-Through operational/unknown
    /// pre-dispatch refusals return non-fatal `Ok(InputDispatch::PassThroughRefusal(AppReply))`.
    #[allow(clippy::too_many_arguments)]
    async fn send_input(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
        tool: &'static str,
        forwarded: Value,
        app: &str,
        window_point: Option<(f64, f64)>,
    ) -> Result<InputDispatch, AppError> {
        let envelope = self
            .send_input_raw(inner, ctx, key, tool, forwarded.clone(), app, window_point)
            .await?;
        if let Some(mut error) = driver_error(&envelope, Some(tool), Some(&forwarded)) {
            if can_pass_through_refusal(tool, &envelope, &forwarded, &error) {
                return Ok(InputDispatch::PassThroughRefusal(refused_app_reply(
                    &envelope, &error,
                )));
            }
            if driver_outcome_safety(Some(tool), &envelope, Some(&forwarded)).possible_commit {
                error.effect_started = true;
            }
            return Err(app_error(&error));
        }
        Ok(InputDispatch::Envelope(envelope))
    }

    /// Host-controlled read-only listing of macOS menu bar extras (`menu_bar_extras` with
    /// `operation: "system"` / `"list"` only; mutating keys/operations are refused before dispatch
    /// and excluded security/vault or GOAT items are filtered out).
    async fn list_menu_bar_extras(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        for forbidden in ["operation", "item", "menu_item", "open_handle"] {
            if args_map.contains_key(forbidden) {
                return Err(not_sent(
                    "invalid_argument",
                    "list_menu_bar_extras is read-only and does not accept mutating menu bar arguments.",
                    "Pass only optional pid, owner_pid, or timeout_ms.",
                ));
            }
        }
        let requested_pid = match args_map.get("pid") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64().filter(|p| *p > 0) {
                Some(p) => Some(p),
                None => {
                    return Err(not_sent(
                        "invalid_argument",
                        "pid must be a positive integer.",
                        "Pass a valid process pid or omit pid to inspect SystemUIServer.",
                    ));
                }
            },
        };
        let owner_pid = match args_map.get("owner_pid") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64().filter(|p| *p > 0) {
                Some(p) => Some(p),
                None => {
                    return Err(not_sent(
                        "invalid_argument",
                        "owner_pid must be a positive integer.",
                        "Pass a valid owner_pid or omit it.",
                    ));
                }
            },
        };
        let timeout_ms = args_map
            .get("timeout_ms")
            .or_else(|| args_map.get("timeoutMs"))
            .and_then(Value::as_u64)
            .map(|ms| ms.clamp(100, 10_000));
        let mut apps_reply = {
            let driver = self
                .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
                .await?;
            driver
                .call_envelope("list_apps", json!({}), ctx.deadline)
                .await
        };
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &apps_reply.envelope);
        if is_driver_connection_lost(&apps_reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped
            && self
                .recover_dead_session_locked(
                    inner,
                    &apps_reply.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            apps_reply = live_driver
                .call_envelope("list_apps", json!({}), ctx.deadline)
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &apps_reply.envelope);
            if is_driver_connection_lost(&apps_reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
        }
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(err) = driver_error(&apps_reply.envelope, Some("list_apps"), None) {
            return Err(app_error(&err));
        }
        let pid_apps: HashMap<u64, (Option<String>, Option<String>)> =
            driver_value(&apps_reply.envelope)
                .and_then(|v| v.get("apps").or_else(|| v.get("applications")))
                .and_then(Value::as_array)
                .map(|apps| {
                    apps.iter()
                        .filter_map(|app| {
                            let obj = app.as_object()?;
                            let pid = obj.get("pid").and_then(Value::as_u64)?;
                            let bundle_id = obj
                                .get("bundle_id")
                                .or_else(|| obj.get("bundleId"))
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            let name = obj
                                .get("name")
                                .or_else(|| obj.get("app"))
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                            Some((pid, (bundle_id, name)))
                        })
                        .collect()
                })
                .unwrap_or_default();
        let is_excluded_pid = |pid: u64| -> bool {
            pid_apps.get(&pid).is_some_and(|(bundle_id, name)| {
                bundle_id
                    .as_deref()
                    .is_some_and(super::manifest::is_excluded_application)
                    || name
                        .as_deref()
                        .is_some_and(super::manifest::is_excluded_application)
            })
        };
        let target_pid = if let Some(pid) = requested_pid {
            if is_excluded_pid(pid) {
                return Err(not_sent(
                    "app_excluded",
                    "This application's menu bar extras are excluded by safety policy.",
                    "Inspect only SystemUIServer or approved, non-excluded applications.",
                ));
            }
            let is_system_ui = pid_apps.get(&pid).is_some_and(|(bundle_id, _)| {
                bundle_id
                    .as_deref()
                    .is_some_and(|b| b.eq_ignore_ascii_case("com.apple.systemuiserver"))
            });
            let is_admitted_pid = is_system_ui
                || inner
                    .bound
                    .values()
                    .any(|b| b.pid == pid && inner.admitted.contains(&b.app_id))
                || pid_apps.get(&pid).is_some_and(|(bundle_id, _)| {
                    bundle_id
                        .as_deref()
                        .is_some_and(|b| inner.admitted.contains(&app_key(b)))
                });
            if !is_admitted_pid {
                return Err(not_sent(
                    "app_not_approved",
                    "That pid is not SystemUIServer or an approved application.",
                    "Omit pid to inspect SystemUIServer, or approve the application first.",
                ));
            }
            pid
        } else {
            let sys_args = json!({"operation": "system"});
            let mut sys_reply = {
                let driver = self
                    .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
                    .await?;
                driver
                    .call_envelope("menu_bar_extras", sys_args.clone(), ctx.deadline)
                    .await
            };
            let mut person_stopped =
                self.dispatch_embedded_daemon_signals(inner, &sys_reply.envelope);
            if is_driver_connection_lost(&sys_reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            } else if !person_stopped
                && self
                    .recover_dead_session_locked(
                        inner,
                        &sys_reply.envelope,
                        Some(&ctx.thread),
                        ctx.deadline,
                    )
                    .await
                    == SessionRecoveryOutcome::RevivedOnExistingTransport
                && let Some(live_driver) = inner.driver.as_ref()
            {
                sys_reply = live_driver
                    .call_envelope("menu_bar_extras", sys_args.clone(), ctx.deadline)
                    .await;
                person_stopped = self.dispatch_embedded_daemon_signals(inner, &sys_reply.envelope);
                if is_driver_connection_lost(&sys_reply.envelope)
                    || inner
                        .driver
                        .as_ref()
                        .is_some_and(CuaDriver::is_connection_lost)
                {
                    self.handle_driver_drop_locked(inner).await;
                }
            }
            if person_stopped {
                return Err(Self::emergency_stopped_error());
            }
            if let Some(err) = driver_error(
                &sys_reply.envelope,
                Some("menu_bar_extras"),
                Some(&sys_args),
            ) {
                return Err(app_error(&err));
            }
            let Some(pid) = driver_value(&sys_reply.envelope)
                .and_then(|v| v.get("pid").or_else(|| v.get("system_ui_server_pid")))
                .and_then(Value::as_u64)
                .filter(|p| *p > 0)
            else {
                return Err(not_sent(
                    "unavailable",
                    "Could not resolve SystemUIServer pid for menu bar extras.",
                    "Pass an explicit pid or observe the app window instead.",
                ));
            };
            pid
        };
        let mut list_args = Map::new();
        list_args.insert("operation".into(), json!("list"));
        list_args.insert("pid".into(), json!(target_pid));
        if let Some(owner) = owner_pid {
            list_args.insert("owner_pid".into(), json!(owner));
        }
        if let Some(ms) = timeout_ms {
            list_args.insert("timeout_ms".into(), json!(ms));
        }
        let list_val = Value::Object(list_args);
        let mut reply = {
            let driver = self
                .driver_for_thread(inner, None, Some(&ctx.thread), ctx.deadline)
                .await?;
            driver
                .call_envelope("menu_bar_extras", list_val.clone(), ctx.deadline)
                .await
        };
        let mut person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome(inner, &reply.envelope);
        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            self.handle_driver_drop_locked(inner).await;
        } else if !person_stopped
            && self
                .recover_dead_session_locked(
                    inner,
                    &reply.envelope,
                    Some(&ctx.thread),
                    ctx.deadline,
                )
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && let Some(live_driver) = inner.driver.as_ref()
        {
            reply = live_driver
                .call_envelope("menu_bar_extras", list_val.clone(), ctx.deadline)
                .await;
            person_stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
            Self::record_driver_call_outcome(inner, &reply.envelope);
            if is_driver_connection_lost(&reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
            }
        }
        if person_stopped {
            return Err(Self::emergency_stopped_error());
        }
        if let Some(err) = driver_error(&reply.envelope, Some("menu_bar_extras"), Some(&list_val)) {
            return Err(app_error(&err));
        }
        let mut value = driver_value(&reply.envelope)
            .cloned()
            .unwrap_or_else(|| json!({"pid": target_pid, "items": []}));
        if let Some(items) = value.get_mut("items").and_then(Value::as_array_mut) {
            items.retain(|item| {
                let Some(obj) = item.as_object() else {
                    return true;
                };
                if ["owner_pid", "host_pid"]
                    .iter()
                    .filter_map(|k| obj.get(*k).and_then(Value::as_u64))
                    .any(&is_excluded_pid)
                {
                    return false;
                }
                ![
                    "bundle_id",
                    "owner_bundle_id",
                    "app",
                    "owner_app",
                    "identifier",
                    "title",
                ]
                .iter()
                .filter_map(|k| obj.get(*k).and_then(Value::as_str))
                .any(super::manifest::is_excluded_application)
            });
        }
        Ok(AppReply {
            value,
            effect: Effect::NotSent,
            image: None,
        })
    }

    /// Builds selection arguments from the bound window's references, runs the approval, pause,
    /// and lease gates, and dispatches `select_text`; a driver without the tool is refused
    /// unsupported, nothing sent.
    async fn select_text(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        args: &Value,
    ) -> Result<AppReply, AppError> {
        let (app, target_pid, target_window_id) = {
            let bound = Self::bound_window(inner, ctx)?;
            (
                bound
                    .bundle_id
                    .clone()
                    .unwrap_or_else(|| bound.app_id.clone()),
                bound.pid,
                bound.window_id,
            )
        };
        self.approved(inner, ctx, &app).await?;
        self.activity_handle().touch_session(&ctx.thread);
        // Promote the admitted target window before driver dispatch (matching `input`) so live
        // preview cards immediately follow window switches even while the driver call is pending
        // or if it later returns an error.
        if target_window_id > 0
            && let Ok(pid32) = u32::try_from(target_pid)
        {
            self.promote_live_target(&ctx.thread, pid32, target_window_id);
        }
        self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
            .await?;
        let key = Self::bound_key(ctx).expect("bound above");
        let empty = Map::new();
        let args_map = args.as_object().unwrap_or(&empty);
        let observations = inner.observations.entry(ctx.thread.clone()).or_default();
        let resolve = |el: &Map<String, Value>, b: &BoundWindow| {
            let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
            let element = super::desktop::observations::ElementRef {
                id: text("id"),
                target_id: text("targetId"),
                observation_id: text("observationId"),
                surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
            };
            if element.target_id != b.target_id || element.surface_generation != b.epoch {
                return None;
            }
            observations
                .index
                .resolve_element(&element)
                .map(str::to_owned)
        };
        let bound = inner.bound.get(&key).expect("bound above");
        super::desktop::browser_surface::guard(bound, "select_text", args_map, &resolve)?;
        let forwarded =
            super::desktop::selection_extras::select_text_args(args_map, bound, resolve)
                .map_err(|e| app_error(&e))?;
        let forwarded = Value::Object(forwarded);
        let envelope = self
            .send_input_raw(
                inner,
                ctx,
                &key,
                "select_text",
                forwarded.clone(),
                &app,
                None,
            )
            .await?;
        if super::desktop::selection_extras::tool_unavailable(&envelope, "select_text", &forwarded)
        {
            return Err(not_sent(
                "unsupported",
                super::desktop::selection_extras::SELECT_TEXT_UNSUPPORTED,
                "Use setValue(target, value) to replace the field's whole value.",
            ));
        }
        if let Some(mut error) =
            super::desktop::selection_extras::driver_failure(&envelope, "select_text", &forwarded)
        {
            if can_pass_through_refusal("select_text", &envelope, &forwarded, &error) {
                return Ok(refused_app_reply(&envelope, &error));
            }
            if driver_outcome_safety(Some("select_text"), &envelope, Some(&forwarded))
                .possible_commit
            {
                error.effect_started = true;
            }
            return Err(app_error(&error));
        }
        Ok(input_reply("select_text", &envelope, None))
    }

    /// Prepares `app.waitFor` under `inner`, returning `(pid, window_id, initial_generation)` so
    /// the caller can release the `inner` mutex BEFORE entering the multi-tick polling loop.
    async fn prepare_wait_for(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
    ) -> Result<(u64, u64, u64), AppError> {
        let (app, target_pid, target_window_id) = {
            let bound = Self::bound_window(inner, ctx)?;
            (
                bound
                    .bundle_id
                    .clone()
                    .unwrap_or_else(|| bound.app_id.clone()),
                bound.pid,
                bound.window_id,
            )
        };
        self.approved(inner, ctx, &app).await?;
        self.activity_handle().touch_session(&ctx.thread);
        if target_window_id > 0
            && let Ok(pid32) = u32::try_from(target_pid)
        {
            self.promote_live_target(&ctx.thread, pid32, target_window_id);
        }
        self.driver_for_thread(inner, Some(&app), Some(&ctx.thread), ctx.deadline)
            .await?;
        if inner.driver.is_none() {
            return Err(Self::driver_unavailable_error());
        }
        Ok((target_pid, target_window_id, inner.generation))
    }

    /// Runs `app.waitFor` WITHOUT holding `self.inner` across poll sleeps, checking
    /// `connection_generation` on every tick and preserving `WaitOutcome.category` and `evidence`.
    async fn run_wait_for_unlocked(
        &self,
        ctx: &AppCallCtx,
        args: &Value,
        target_pid: u64,
        target_window_id: u64,
        initial_generation: u64,
    ) -> Result<AppReply, AppError> {
        let empty = Map::new();
        let outcome = super::desktop::wait::run_desktop_wait(
            &UnlockedWaitVia {
                engine: self,
                thread: &ctx.thread,
                target_pid: u32::try_from(target_pid).ok(),
                initial_generation,
                deadline: ctx.deadline,
            },
            args.as_object().unwrap_or(&empty),
            target_pid,
            target_window_id,
            deadline_ms(ctx.deadline),
        )
        .await
        .map_err(|e| app_error(&e))?;
        let mut value = outcome.value;
        if let Some(map) = value.as_object_mut() {
            map.insert("category".into(), json!(outcome.category));
            map.insert("evidence".into(), json!(outcome.evidence));
        }
        Ok(AppReply {
            value,
            effect: Effect::NotSent,
            image: None,
        })
    }
}

fn cua_pair(value: Option<&Value>) -> Option<(f64, f64)> {
    let val = value?;
    if let Some(arr) = val.as_array()
        && arr.len() >= 2
    {
        let x = arr[0].as_f64()?;
        let y = arr[1].as_f64()?;
        return (x.is_finite() && y.is_finite()).then_some((x, y));
    }
    let obj = val.as_object()?;
    let x = obj.get("x").and_then(Value::as_f64)?;
    let y = obj.get("y").and_then(Value::as_f64)?;
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

fn normalize_cua_window_point_with_basis(
    point: (f64, f64),
    bound: Option<&BoundWindow>,
    fallback_basis: Option<super::desktop::frames::Rect>,
) -> Option<AgentCursorPoint> {
    if !point.0.is_finite() || !point.1.is_finite() {
        return None;
    }
    let basis = bound
        .and_then(|b| {
            b.window_bounds
                .or(b.frames_basis)
                .or_else(|| b.latest_screenshot.as_ref().map(|s| s.basis))
        })
        .or(fallback_basis);
    let (w, h) = basis
        .filter(|r| r.w.is_finite() && r.h.is_finite() && r.w > 0.0 && r.h > 0.0)
        .map(|r| (r.w, r.h))
        .or_else(|| {
            bound
                .and_then(|b| b.latest_screenshot.as_ref())
                .filter(|s| s.pixel_width > 0.0 && s.pixel_height > 0.0)
                .map(|s| (s.pixel_width, s.pixel_height))
        })
        .unwrap_or((1280.0, 800.0));
    Some(AgentCursorPoint {
        fx: (point.0 / w).clamp(0.0, 1.0),
        fy: (point.1 / h).clamp(0.0, 1.0),
    })
}

fn cua_element_cursor_point(token: &str, bound: Option<&BoundWindow>) -> Option<AgentCursorPoint> {
    let bound = bound?;
    let placed = bound.frames.as_ref()?.get(token).copied();
    let basis = bound
        .window_bounds
        .or(bound.frames_basis)
        .or_else(|| bound.latest_screenshot.as_ref().map(|s| s.basis));
    super::desktop::frames::aim_of(placed, basis).map(|p| AgentCursorPoint { fx: p.fx, fy: p.fy })
}

fn cua_basis_rect(value: &Value) -> Option<super::desktop::frames::Rect> {
    let b = value.as_object()?;
    let x = b.get("x").and_then(Value::as_f64)?;
    let y = b.get("y").and_then(Value::as_f64)?;
    let w = b
        .get("w")
        .or_else(|| b.get("width"))
        .and_then(Value::as_f64)?;
    let h = b
        .get("h")
        .or_else(|| b.get("height"))
        .and_then(Value::as_f64)?;
    (x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0)
        .then_some(super::desktop::frames::Rect { x, y, w, h })
}

fn driver_cursor_config(driver: &CuaDriver, desired: &HostCursorConfig) -> HostCursorConfig {
    let mut config = desired.clone();
    if driver.helper_owns_overlay() {
        config.agent_cursor_enabled = false;
    }
    config
}

fn cua_action_points(
    tool: &str,
    forwarded: &Map<String, Value>,
    window_point: Option<(f64, f64)>,
    bound: Option<&BoundWindow>,
    fallback_point: Option<AgentCursorPoint>,
) -> Vec<(AgentCursorPoint, bool)> {
    let is_window_points =
        forwarded.get("coordinate_space").and_then(Value::as_str) == Some("window_points");
    let forwarded_basis = forwarded.get("window_basis").and_then(cua_basis_rect);
    let normalize_window =
        |pt: (f64, f64)| normalize_cua_window_point_with_basis(pt, bound, forwarded_basis);
    let token_point = |key: &str| {
        forwarded
            .get(key)
            .and_then(Value::as_str)
            .and_then(|token| cua_element_cursor_point(token, bound))
    };
    let pixel_point = |x_key: &str, y_key: &str| -> Option<AgentCursorPoint> {
        let x = forwarded.get(x_key).and_then(Value::as_f64)?;
        let y = forwarded.get(y_key).and_then(Value::as_f64)?;
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        if is_window_points {
            return normalize_window((x, y));
        }
        if let Some(shot) = bound
            .and_then(|b| b.latest_screenshot.as_ref())
            .filter(|s| s.pixel_width > 0.0 && s.pixel_height > 0.0)
        {
            return Some(AgentCursorPoint {
                fx: (x / shot.pixel_width).clamp(0.0, 1.0),
                fy: (y / shot.pixel_height).clamp(0.0, 1.0),
            });
        }
        normalize_window((x, y))
    };

    if tool == "drag" {
        let from_pt = token_point("from_element")
            .or_else(|| token_point("source_element"))
            .or_else(|| {
                cua_pair(
                    forwarded
                        .get("from_point")
                        .or_else(|| forwarded.get("from")),
                )
                .and_then(normalize_window)
            })
            .or_else(|| pixel_point("from_x", "from_y"))
            .unwrap_or(AgentCursorPoint { fx: 0.5, fy: 0.5 });
        let to_pt = token_point("to_element")
            .or_else(|| token_point("destination_element"))
            .or_else(|| {
                cua_pair(forwarded.get("to_point").or_else(|| forwarded.get("to")))
                    .and_then(normalize_window)
            })
            .or_else(|| pixel_point("to_x", "to_y"))
            .or_else(|| window_point.and_then(normalize_window))
            .unwrap_or(AgentCursorPoint { fx: 0.5, fy: 0.5 });
        return vec![(from_pt, false), (to_pt, true)];
    }

    let resolved = window_point
        .and_then(normalize_window)
        .or_else(|| cua_pair(forwarded.get("window_point")).and_then(normalize_window))
        .or_else(|| token_point("element_token").or_else(|| token_point("element")))
        .or_else(|| pixel_point("x", "y"))
        .or(fallback_point)
        .unwrap_or(AgentCursorPoint { fx: 0.5, fy: 0.5 });
    let acting = tool != "move_cursor";
    vec![(resolved, acting)]
}

enum InputDispatch {
    Envelope(Value),
    PassThroughRefusal(AppReply),
}

/// Only pre-dispatch Tier 2 refusals where nothing could have been committed may pass through
/// as a non-fatal `RefusedResult` (`Effect::NotSent`). Any error with `effect_started`,
/// `possible_commit`, or transport/generic failure codes (`downstream_failure`, `unknown_outcome`,
/// `unavailable`) MUST return `Err(AppError)`.
fn can_pass_through_refusal(
    tool: &str,
    envelope: &Value,
    forwarded: &Value,
    error: &ScreenRunError,
) -> bool {
    if error.effect_started
        || error.safety.as_ref().is_some_and(|s| s.possible_commit)
        || driver_outcome_safety(Some(tool), envelope, Some(forwarded)).possible_commit
        || matches!(
            error.code,
            "downstream_failure" | "unknown_outcome" | "unavailable"
        )
    {
        return false;
    }
    let raw_code = driver_refusal_code(envelope);
    classify_refusal_tier(raw_code, error.code) == RefusalTier::PassThrough
}

/// Builds a non-fatal Tier 2 Pass-Through `AppReply` (`category: "refused"`, `recoverable: true`,
/// `effect: Effect::NotSent`) carrying a PII-zero `SafeRefusalCode`, host-cataloged static hint,
/// and optional whitelisted `nextCall` / `playbook` / `retryAfterMs`.
fn refused_app_reply(envelope: &Value, error: &ScreenRunError) -> AppReply {
    let raw_code = driver_refusal_code(envelope)
        .or(error.detail.as_deref())
        .unwrap_or(error.code);
    let safe_code = SafeRefusalCode::parse_or_unknown(raw_code);
    let guidance = pass_through_guidance(raw_code);
    let recovery_action = match error.recovery_action.unwrap_or(guidance.recovery_action) {
        RecoveryAction::Retry => RecoveryAction::Retry,
        // Tier 2 Pass-Through never returns `stop` or `ask_user` — continue & adapt by default.
        _ => RecoveryAction::UseDifferentTool,
    };
    let next_call =
        project_safe_next_call(driver_structured_payload(envelope)).or(guidance.next_call);
    let refusal_meta = driver_refusal_metadata(envelope);
    let retry_after_ms = driver_retry_after_ms(envelope)
        .or_else(|| refusal_meta.as_ref().and_then(|m| m.retry_after_ms));
    let mut refusal = json!({
        "recoverable": true,
        "effectStarted": false,
        "nothingSent": true,
        "code": error.code,
        "refusalCode": safe_code.as_str(),
        "recoveryAction": recovery_action.as_str(),
        "reason": guidance.reason,
        "nextStep": guidance.next_step,
    });
    if let Some(meta) = refusal_meta {
        if let Some(driver_code) = meta.driver_code {
            refusal["driverCode"] = json!(driver_code);
        }
        if meta.human_yield {
            refusal["humanYield"] = json!(true);
        }
        if let Some(frontmost) = meta.frontmost {
            refusal["frontmost"] = json!(frontmost);
        }
        if let Some(window_scope) = meta.window_scope {
            refusal["windowScope"] = json!(window_scope);
        }
        if let Some(idle_ms) = meta.idle_ms {
            refusal["idleMs"] = json!(idle_ms);
        }
    }
    if let Some(next_call) = next_call {
        refusal["nextCall"] = json!(next_call);
    }
    if let Some(playbook) = guidance.playbook {
        refusal["playbook"] = json!(playbook);
    }
    if let Some(ms) = retry_after_ms {
        refusal["retryAfterMs"] = json!(ms);
    }
    let body = json!({
        "category": "refused",
        "result": Value::Null,
        "warnings": Vec::<String>::new(),
        "evidence": error.evidence,
        "recovery_action": recovery_action.as_str(),
        "refusal": refusal,
    });
    AppReply {
        value: body,
        effect: Effect::NotSent,
        image: None,
    }
}

struct DriverEvidenceVia<'a> {
    engine: &'a CuaAppEngine,
    driver: &'a CuaDriver,
}

#[async_trait]
impl EvidenceDriver for DriverEvidenceVia<'_> {
    async fn list_windows(&self, pid: u64, deadline_ms: i64) -> Result<Value, Box<ScreenRunError>> {
        let reply = self
            .driver
            .call_envelope("list_windows", json!({"pid": pid}), instant_of(deadline_ms))
            .await;
        if self
            .engine
            .dispatch_embedded_daemon_signals_for_driver(self.driver, &reply.envelope)
        {
            return Err(Box::new(fail(
                "stopped_by_person",
                "Stopped computer use (Esc).",
            )));
        }
        Ok(reply.envelope)
    }

    fn now_ms(&self) -> i64 {
        now_ms()
    }
}

/// An input's reply from a pre-classified `DispatchResult` (after `without_unproven_close`,
/// `verify: true` window diffing, or `confirm_by_tree`).
fn input_reply_from_result(
    tool: &str,
    reply: &Value,
    result: super::desktop::driver_replies::DispatchResult,
    window_point: Option<(f64, f64)>,
) -> AppReply {
    let possible_commit = driver_outcome_safety(Some(tool), reply, None).possible_commit;
    let effect = match result.category {
        DispatchCategory::Refused if !possible_commit => Effect::NotSent,
        DispatchCategory::Refused | DispatchCategory::Unverifiable => Effect::Unknown,
        _ => Effect::Started,
    };
    let value = super::desktop::target_points::annotate_pointer_value(
        result.value.as_ref(),
        window_point,
        Some(tool),
    )
    .or(result.value);
    let mut body = json!({
        "category": category_name(result.category),
        "result": value.unwrap_or(Value::Null),
        "warnings": result.warnings,
        "evidence": result.evidence,
    });
    if let (Some(map), Some(action)) = (body.as_object_mut(), result.recovery_action) {
        map.insert("recovery_action".into(), json!(action.as_str()));
    }
    if result.category == DispatchCategory::Refused && !possible_commit {
        let raw_code = driver_refusal_code(reply).unwrap_or("driver_refused");
        if classify_refusal_tier(Some(raw_code), "driver_refused") == RefusalTier::PassThrough {
            let safe_code = SafeRefusalCode::parse_or_unknown(raw_code);
            let guidance = pass_through_guidance(raw_code);
            let action = match result.recovery_action.unwrap_or(guidance.recovery_action) {
                RecoveryAction::Retry => RecoveryAction::Retry,
                _ => RecoveryAction::UseDifferentTool,
            };
            let next_call =
                project_safe_next_call(driver_structured_payload(reply)).or(guidance.next_call);
            let mut refusal = json!({
                "recoverable": true,
                "effectStarted": false,
                "nothingSent": true,
                "code": "driver_refused",
                "refusalCode": safe_code.as_str(),
                "recoveryAction": action.as_str(),
                "reason": guidance.reason,
                "nextStep": guidance.next_step,
            });
            if let Some(next_call) = next_call {
                refusal["nextCall"] = json!(next_call);
            }
            if let Some(playbook) = guidance.playbook {
                refusal["playbook"] = json!(playbook);
            }
            if let Some(ms) = driver_retry_after_ms(reply) {
                refusal["retryAfterMs"] = json!(ms);
            }
            if let Some(map) = body.as_object_mut() {
                map.insert("refusal".into(), refusal);
            }
        }
    }
    AppReply {
        value: body,
        effect,
        image: None,
    }
}

/// An input's reply: the driver's verdict as the effect (refused = nothing sent, unverifiable =
/// unknown, else started), with pointer annotation.
fn input_reply(tool: &str, reply: &Value, window_point: Option<(f64, f64)>) -> AppReply {
    let result = driver_result(tool, reply);
    input_reply_from_result(tool, reply, result, window_point)
}

/// Retires driver-held snapshots, screenshots, and element tokens after a driver replacement.
fn retire_driver_reads(bound: &mut BoundWindow) {
    bound.browser_surface.clear();
    bound.observation_id = None;
    bound.snapshot_id = None;
    bound.diff_baseline = false;
    bound.full_observation_id = None;
    bound.structural_diff = false;
    bound.last_read_cut = false;
    bound.pages = None;
    bound.within_pages = None;
    bound.last_tree = None;
    bound.elements_by_token = None;
    bound.screenshots.clear();
    bound.latest_screenshot = None;
    bound.points_stale = Some(super::desktop::target_points::PointsStale::Restart);
}

fn category_name(category: DispatchCategory) -> &'static str {
    match category {
        DispatchCategory::Confirmed => "confirmed",
        DispatchCategory::Partial => "partial",
        DispatchCategory::Refused => "refused",
        DispatchCategory::SuspectedNoop => "suspected_noop",
        DispatchCategory::Unverifiable => "unverifiable",
    }
}

impl CuaAppEngine {
    /// Finishes and removes a cell's [CellWindowTracker], querying `list_windows` within the
    /// remaining cell deadline unless `skip_end_read` is set (`DF-205`).
    pub async fn finish_cell_windows(
        &self,
        thread: &ThreadId,
        cell_id: &str,
        skip_end_read: bool,
        cell_deadline_ms: Option<i64>,
    ) -> Result<CellWindowsOutcome, AppError> {
        let mut inner = self.inner.lock().await;
        let tracker = inner
            .cell_trackers
            .remove(&(thread.clone(), cell_id.to_owned()));
        let Some(tracker) = tracker else {
            return Ok(CellWindowsOutcome::default());
        };
        if skip_end_read {
            return Ok(tracker.finish(None));
        }
        let Some(driver) = inner.driver.as_ref().filter(|d| !d.is_connection_lost()) else {
            return Ok(tracker.finish(None));
        };
        let via = DriverEvidenceVia {
            engine: self,
            driver,
        };
        finish_cell_tracker(&via, Some(&tracker), false, cell_deadline_ms)
            .await
            .map_err(|e| app_error(&e))
    }

    async fn call_inner(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        args: Value,
    ) -> Result<AppReply, AppError> {
        let batch_info = args.get("batch").and_then(|b| {
            let size = b.get("size")?.as_u64()?;
            let index = b.get("index").and_then(Value::as_u64).unwrap_or(0);
            Some((index, size))
        });
        let grouped = batch_info.is_some_and(|(_, size)| size > 1);
        // A grouped input's cell marker (batch: {index, size}) is for the cell's group admission
        // only; v1 strips it before any desktop call (DesktopInputPlan.ts:56 desktopCallArgs) and
        // the pinned driver refuses unknown arguments.
        let args = match args {
            Value::Object(mut map) => {
                map.remove("batch");
                Value::Object(map)
            }
            other => other,
        };
        if self.desk.plan_mode(&ctx.thread).await {
            return Err(not_sent(
                "plan_mode_read_only",
                "Computer use is refused while this thread is in Plan mode (read-only).",
                "Switch out of Plan mode before using desktop apps.",
            ));
        }
        if !self.is_enabled() {
            self.stop_for_disabled().await;
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.is_session_locked() {
            return Err(Self::screen_locked_error());
        }
        // Privacy Rule 3: block agent operations targeting this thread, PID, or app while a
        // paired person holds live-view control.
        let pre_target_pid = ctx
            .binding
            .and_then(|b| u32::try_from(b.pid).ok())
            .or_else(|| {
                args.get("pid")
                    .and_then(Value::as_u64)
                    .and_then(|p| u32::try_from(p).ok())
            });
        let pre_target_app = args
            .get("bundle_id")
            .or_else(|| args.get("bundleId"))
            .or_else(|| args.get("app_id"))
            .or_else(|| args.get("appId"))
            .or_else(|| args.get("app"))
            .and_then(Value::as_str);
        if method != AppMethod::EndForeground
            && self.live_control_state.is_thread_pid_or_app_controlled(
                &ctx.thread,
                pre_target_pid,
                pre_target_app,
            )
        {
            return Err(not_sent(
                "user_in_control",
                "The person is currently controlling this app from live view.",
                "Wait until the person gives back control, then observe and continue.",
            ));
        }
        let run = (ctx.thread.clone(), ctx.run_id.clone());
        if self
            .declined
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&run)
        {
            return Err(permission_declined());
        }
        if self
            .grants_missing
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            self.wait_for_grants(&ctx).await?;
        } else if self
            .prompted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&run)
            && self
                .desk
                .permissions_declined(&ctx.thread, &ctx.run_id)
                .await
        {
            // This run saw the request and the person declined it after the grants arrived.
            self.declined
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(run);
            return Err(permission_declined());
        }
        // One app call at a time on this host: the driver serves one input at a time, and the
        // gates read and update shared state.
        let Ok(mut inner_guard) = tokio::time::timeout_at(ctx.deadline, self.inner.lock()).await
        else {
            return Err(not_sent(
                "timeout",
                "Another app call held computer use until this call's time ran out.",
                "Observe the window, then call again.",
            ));
        };
        let inner = &mut *inner_guard;
        inner.last_driver_resolve_ms = None;
        // Re-check after waiting for grants / acquiring inner lock so toggling Computer Use off
        // or pressing Esc mid-flight still fails closed immediately.
        if self.desk.plan_mode(&ctx.thread).await {
            return Err(not_sent(
                "plan_mode_read_only",
                "Computer use is refused while this thread is in Plan mode (read-only).",
                "Switch out of Plan mode before using desktop apps.",
            ));
        }
        if !self.is_enabled() {
            let confirmed = Self::stop_driver_and_monitor(
                &self.active_kill,
                &self.capture_cancel_dirty,
                &self.unconfirmed_stop_fenced,
                self.stop_shutdown_timeout(),
                inner,
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
            }
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.is_session_locked() {
            return Err(Self::screen_locked_error());
        }
        self.drain_revocations(inner);
        // Re-check after acquiring `inner` so an agent call targeting this thread OR the same app
        // process (via `inner.bound`, `ctx.binding`, `args.pid`, or `bundle_id`/`app_id`/`app`) is
        // refused `user_in_control` while a paired person holds desktop live control.
        if method != AppMethod::EndForeground {
            let bound_pid = Self::bound_key(&ctx)
                .and_then(|k| inner.bound.get(&k))
                .and_then(|b| u32::try_from(b.pid).ok())
                .or(pre_target_pid);
            if self.live_control_state.is_thread_pid_or_app_controlled(
                &ctx.thread,
                bound_pid,
                pre_target_app,
            ) {
                return Err(not_sent(
                    "user_in_control",
                    "The person is currently controlling this app from live view.",
                    "Wait until the person gives back control, then observe and continue.",
                ));
            }
        }
        // A pause refuses every method at once, reads included, before any driver traffic
        // (owner 2026-12-03: a paused list_windows waited 15 s for its deadline).
        if method != AppMethod::EndForeground {
            self.hold_while_paused(inner, &ctx).await?;
        }
        if self
            .restart_driver
            .swap(false, std::sync::atomic::Ordering::SeqCst)
            && let Some(old) = inner.driver.take()
        {
            inner.cursor_synced = None;
            self.overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reset_for_new_driver();
            let timeout = ctx
                .deadline
                .saturating_duration_since(tokio::time::Instant::now());
            // Started before the grants: macOS caches them per process.
            let confirmed = Self::shutdown_driver_cancel_safe(
                &self.active_kill,
                &self.unconfirmed_stop_fenced,
                inner,
                old,
                timeout,
            )
            .await;
            if !confirmed {
                self.mark_unconfirmed_stop_locked(inner);
                return Err(Self::driver_stop_unconfirmed_error());
            }
            self.capture_cancel_dirty
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        if inner.unconfirmed_stop_fence {
            return Err(Self::driver_stop_unconfirmed_error());
        }
        if grouped {
            let group_tool = match method {
                AppMethod::InvokeMenu => Some("invoke_menu"),
                AppMethod::SelectText => Some("select_text"),
                AppMethod::Hover => Some("move_cursor"),
                other => input_tool(other),
            };
            let preflighted = inner.preflighted_browser_groups.remove(&(
                ctx.thread.clone(),
                ctx.cell_id.clone(),
                ctx.call_id,
            ));
            if !preflighted
                && let Some(tool_name) = group_tool
                && let Ok(_) = Self::bound_window(inner, &ctx)
                && let Some(key) = Self::bound_key(&ctx)
                && let Some(bound) = inner.bound.get(&key)
            {
                let empty = Map::new();
                let args_map = args.as_object().unwrap_or(&empty);
                let obs = inner.observations.get(&ctx.thread);
                let resolve = |el: &Map<String, Value>, b: &BoundWindow| -> Option<String> {
                    let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                    let element = super::desktop::observations::ElementRef {
                        id: text("id"),
                        target_id: text("targetId"),
                        observation_id: text("observationId"),
                        surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                    };
                    if element.target_id != b.target_id || element.surface_generation != b.epoch {
                        return None;
                    }
                    obs?.index.resolve_element(&element).map(str::to_owned)
                };
                if let Some(error) = super::desktop::browser_surface::group_refusal_for(
                    bound, tool_name, args_map, &resolve,
                ) {
                    return Err(error);
                }
            }
        }
        let _in_flight = InFlightGuard::enter(
            &self.in_flight_calls,
            &self.in_flight_threads,
            ctx.thread.clone(),
            self.activity_handle(),
        );
        let cursor_target = if matches!(
            method,
            AppMethod::ListApps
                | AppMethod::ListWindows
                | AppMethod::ListMenuBarExtras
                | AppMethod::BindApp
                | AppMethod::LaunchApp
                | AppMethod::Hover
                | AppMethod::Screenshot
        ) {
            None
        } else {
            let bound = Self::bound_key(&ctx).and_then(|key| inner.bound.get(&key));
            Self::app_cursor_target(&ctx, bound)
        };
        if method == AppMethod::EndForeground {
            inner.leases.release_thread(&ctx.thread);
            inner
                .foreground_ended
                .insert((ctx.thread.clone(), ctx.run_id.clone()));
            if let Some(target) = cursor_target.as_ref() {
                self.hide_cursor_target(target, CursorHideReason::Ended);
            }
            {
                let mut bridge = self
                    .overlay_bridge
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(cmd) = bridge.unbind_thread(&ctx.thread) {
                    self.send_active_overlay(cmd);
                }
            }
            if let Some(driver) = inner.driver.as_ref() {
                self.flush_daemon_cursor_forgets(driver).await;
            }
            self.activity_handle().clear_thread(&ctx.thread);
            self.live_control_state.revoke_thread(&ctx.thread);
            return Ok(AppReply {
                value: json!({"ended": true}),
                effect: Effect::NotSent,
                image: None,
            });
        }
        let already_paused_or_stopped =
            self.is_emergency_stopped() || self.pause().is_paused() || self.is_stop_fenced();
        let _cursor_guard = if already_paused_or_stopped {
            None
        } else {
            if cursor_target.is_some() {
                if let Some(bound) = Self::bound_key(&ctx).and_then(|key| inner.bound.get(&key)) {
                    if bound.window_id > 0 {
                        let app = bound.bundle_id.as_deref().unwrap_or(bound.app_id.as_str());
                        self.bind_overlay_target(
                            &ctx,
                            bound.window_id,
                            bound.pid,
                            app,
                            Some(bound),
                        );
                    }
                } else if let Some(binding) = ctx.binding
                    && binding.window_id > 0
                    && let Ok(pid) = u64::try_from(binding.pid)
                    && let Some((app_id, bundle_id)) =
                        inner
                            .bindings
                            .get(&(ctx.thread.clone(), pid, binding.window_id))
                {
                    let app = bundle_id.as_deref().unwrap_or(app_id.as_str());
                    self.bind_overlay_target(&ctx, binding.window_id, pid, app, None);
                }
            }
            match (self.cursor_phases(), cursor_target.as_ref()) {
                (Some(phases), Some(target)) => {
                    self.remember_cursor_target(target);
                    Some(phases.track(
                        target,
                        CallKey::Text(format!("{}\u{0}{}", ctx.cell_id, ctx.call_id)),
                    ))
                }
                _ => None,
            }
        };
        if ctx.binding.is_some_and(|b| b.is_windowless())
            && !matches!(
                method,
                AppMethod::InvokeMenu
                    | AppMethod::EndForeground
                    | AppMethod::BindApp
                    | AppMethod::LaunchApp
                    | AppMethod::ListApps
                    | AppMethod::ListWindows
                    | AppMethod::ListMenuBarExtras
            )
        {
            return Err(not_sent(
                "target_missing",
                "This app handle has no open window (windowId 0).",
                "Call app.menu(['File', 'New']) to open a window, then call screen.app(...) again to bind it.",
            ));
        }
        let verify_state_has_condition = method == AppMethod::VerifyState
            && args.as_object().is_some_and(|map| {
                [
                    "role", "name", "value", "enabled", "selected", "window", "gone",
                ]
                .iter()
                .any(|k| map.contains_key(*k))
            });
        if method == AppMethod::WaitFor || verify_state_has_condition {
            let (target_pid, target_window_id, initial_generation) =
                self.prepare_wait_for(inner, &ctx).await?;
            // Release `self.inner` BEFORE entering `run_desktop_wait` so sleep intervals between
            // poll ticks never block concurrent operations, turn-end cleanup, or emergency stops.
            drop(inner_guard);
            return self
                .run_wait_for_unlocked(
                    &ctx,
                    &args,
                    target_pid,
                    target_window_id,
                    initial_generation,
                )
                .await;
        }
        match method {
            AppMethod::ListApps | AppMethod::ListWindows => {
                self.list(inner, &ctx, method, &args).await
            }
            AppMethod::BindApp => self.bind(inner, &ctx, &args).await,
            AppMethod::GetWindowState
            | AppMethod::GetAccessibilityTree
            | AppMethod::VerifyState => self.observe(inner, &ctx, &args, false).await,
            AppMethod::Screenshot => self.observe(inner, &ctx, &args, true).await,
            AppMethod::EndForeground | AppMethod::WaitFor => unreachable!("handled above"),
            AppMethod::ListMenuBarExtras => self.list_menu_bar_extras(inner, &ctx, &args).await,
            AppMethod::Hover => {
                self.input(inner, &ctx, "move_cursor", &args, batch_info)
                    .await
            }
            AppMethod::InvokeMenu => self.invoke_menu(inner, &ctx, &args).await,
            AppMethod::LaunchApp => self.launch(inner, &ctx, &args).await,
            AppMethod::SelectText => self.select_text(inner, &ctx, &args).await,
            other => match input_tool(other) {
                Some(tool) => self.input(inner, &ctx, tool, &args, batch_info).await,
                None => Err(not_sent(
                    "unsupported",
                    "This app method is not available in this build yet.",
                    "Use observe and the basic inputs instead.",
                )),
            },
        }
    }

    /// Resolves host-trusted `(bundle_or_app_id, window_id)` for audit attribution without
    /// reading untrusted caller arguments (`args`) or copying arbitrary free-form text.
    fn resolve_audit_target(
        &self,
        ctx: &AppCallCtx,
        reply: Option<&AppReply>,
    ) -> (Option<String>, Option<u64>) {
        let mut bundle: Option<String> = None;
        let mut window: Option<u64> = ctx.binding.map(|b| b.window_id).filter(|w| *w > 0);
        let reply_binding = reply.and_then(|r| r.value.get("binding"));
        let reply_window = reply_binding
            .and_then(|b| b.get("windowId").or_else(|| b.get("window_id")))
            .and_then(Value::as_u64)
            .filter(|w| *w > 0);
        let reply_pid = reply_binding
            .and_then(|b| b.get("pid"))
            .and_then(Value::as_u64)
            .filter(|p| *p > 0);
        let effective_pid_window: Option<(u64, u64)> = ctx
            .binding
            .and_then(|b| u64::try_from(b.pid).ok().map(|p| (p, b.window_id)))
            .or_else(|| reply_pid.zip(reply_window));

        if let Ok(inner) = self.inner.try_lock() {
            if let Some(key) = Self::bound_key(ctx)
                && let Some(bound) = inner.bound.get(&key)
            {
                bundle = bound
                    .bundle_id
                    .clone()
                    .or_else(|| Some(bound.app_id.clone()));
                window = window.or(Some(bound.window_id));
            }
            if bundle.is_none()
                && let Some((pid, wid)) = effective_pid_window
                && let Some((app_id, bundle_id)) =
                    inner.bindings.get(&(ctx.thread.clone(), pid, wid))
            {
                bundle = bundle_id.clone().or_else(|| Some(app_id.clone()));
            }
        }
        if bundle.is_none()
            && let Some((pid, wid)) = effective_pid_window
            && let Ok(pid32) = u32::try_from(pid)
        {
            let map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entries) = map.get(&ctx.thread)
                && let Some(info) = entries
                    .iter()
                    .find(|e| e.pid == pid32 && e.window_id == wid)
            {
                bundle = info.bundle_id.clone().or_else(|| Some(info.app_id.clone()));
            }
        }
        if window.is_none() {
            window = reply_window;
        }
        if bundle.is_none() {
            bundle = reply_binding
                .and_then(|b| {
                    b.get("bundleId")
                        .or_else(|| b.get("bundle_id"))
                        .or_else(|| b.get("appId"))
                        .or_else(|| b.get("app_id"))
                        .and_then(Value::as_str)
                })
                .map(str::to_owned);
        }
        (bundle, window)
    }

    fn record_live_target(&self, info: super::live_frames::LiveTargetInfo) {
        {
            let mut map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            let entries = map.entry(info.thread_id.clone()).or_default();
            entries.retain(|e| !(e.pid == info.pid && e.window_id == info.window_id));
            entries.insert(0, info);
            if entries.len() > 16 {
                entries.truncate(16);
            }
        }
        self.live_frames_signal.bump();
    }

    /// Promotes an already-bound window to the front of `live_targets` when an admitted observe
    /// or input call targets it, so switching between two windows of the same app updates the
    /// live preview card to follow the window currently being controlled.
    fn promote_live_target(&self, thread: &ThreadId, pid: u32, window_id: u64) {
        let mut promoted = false;
        {
            let mut map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entries) = map.get_mut(thread)
                && let Some(idx) = entries
                    .iter()
                    .position(|e| e.pid == pid && e.window_id == window_id)
                && idx > 0
            {
                let mut entry = entries.remove(idx);
                entry.updated_at_ms = now_ms();
                entries.insert(0, entry);
                promoted = true;
            }
        }
        if promoted {
            self.live_frames_signal.bump();
        }
    }

    fn update_live_target_title(&self, thread: &ThreadId, pid: u32, window_id: u64, title: &str) {
        let mut changed = false;
        {
            let mut map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entries) = map.get_mut(thread)
                && let Some(entry) = entries
                    .iter_mut()
                    .find(|e| e.pid == pid && e.window_id == window_id)
                && entry.window_title.as_deref() != Some(title)
            {
                entry.window_title = Some(title.to_owned());
                entry.updated_at_ms = now_ms();
                changed = true;
            }
        }
        if changed {
            self.live_frames_signal.bump();
        }
    }

    fn remove_live_target(&self, thread: &ThreadId, pid: u32, window_id: u64) {
        let mut changed = false;
        {
            let mut map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entries) = map.get_mut(thread) {
                let before = entries.len();
                entries.retain(|e| !(e.pid == pid && e.window_id == window_id));
                changed = entries.len() != before;
                if entries.is_empty() {
                    map.remove(thread);
                }
            }
        }
        self.live_target_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(thread.clone(), pid, window_id));
        if changed {
            self.live_control_state.revoke_thread(thread);
            self.live_frames_signal.bump();
        }
    }

    fn record_live_approved(&self, thread: &ThreadId, app: &str) {
        let key = app_key(app);
        {
            let mut denied = self.live_denied.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(set) = denied.get_mut(thread) {
                set.remove(&key);
            }
        }
        let inserted = self
            .live_approved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(thread.clone())
            .or_default()
            .insert(key);
        if inserted {
            self.live_frames_signal.bump();
        }
    }

    fn record_live_denied(&self, thread: &ThreadId, app: &str) {
        let key = app_key(app);
        {
            let mut approved = self.live_approved.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(set) = approved.get_mut(thread) {
                set.remove(&key);
            }
        }
        let inserted = self
            .live_denied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(thread.clone())
            .or_default()
            .insert(key);
        self.live_control_state.revoke_app(Some(thread), app);
        if inserted {
            self.live_frames_signal.bump();
        }
    }

    fn clear_live_targets(&self, thread: &ThreadId) {
        let removed_target = self
            .live_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread)
            .is_some();
        let removed_approved = self
            .live_approved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread)
            .is_some();
        let removed_denied = self
            .live_denied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread)
            .is_some();
        let removed_person = self
            .live_person_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(thread)
            .is_some();
        self.live_target_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(tid, _, _), _| tid != thread);
        self.live_control_state.revoke_thread(thread);
        if removed_target || removed_approved || removed_denied || removed_person {
            self.live_frames_signal.bump();
        }
    }

    fn resolve_live_target(
        &self,
        watch: &super::live_frames::PreviewFrameWatch,
    ) -> Option<super::live_frames::LiveTargetInfo> {
        let map = self.live_targets.lock().unwrap_or_else(|e| e.into_inner());
        let entries = map.get(&watch.thread_id)?;
        if let Some(bundle_id) = watch.bundle_id.as_deref() {
            let want = app_key(bundle_id);
            return entries
                .iter()
                .find(|entry| app_key(entry.bundle_id.as_deref().unwrap_or(&entry.app_id)) == want)
                .cloned();
        }
        if let Some(label) = watch.target.as_deref() {
            let want = app_key(label);
            return entries
                .iter()
                .find(|entry| {
                    entry
                        .app_name
                        .as_deref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(label))
                        || app_key(&entry.app_id) == want
                        || entry
                            .bundle_id
                            .as_deref()
                            .is_some_and(|b| app_key(b) == want)
                })
                .cloned();
        }
        entries.first().cloned()
    }

    /// Builds a host-owned [super::live_frames::LiveFramesHub] wired to this engine's live
    /// bindings, approval/privacy/stop gates, paired-person takeover/input controller, and the
    /// platform capture path (`HelperFrameSource` on macOS, `DriverFrameSource` on Windows/Linux).
    pub fn build_live_frames_hub(self: &Arc<Self>) -> Arc<super::live_frames::LiveFramesHub> {
        let engine_for_provider = self.clone();
        let engine_for_source = self.clone();
        let engine_for_control = self.clone();
        let provider: Arc<dyn super::live_frames::LiveControlProvider> =
            Arc::new(EngineLiveControlProvider(engine_for_provider));
        #[cfg(target_os = "macos")]
        let source: Arc<dyn super::live_frames::FrameCaptureSource> =
            Arc::new(super::live_frames::HelperFrameSource::new(move || {
                let engine = engine_for_source.clone();
                async move {
                    engine
                        .resolve_launch(super::driver::is_helper_busy())
                        .await
                        .and_then(|launch| launch.helper)
                }
            }));
        #[cfg(not(target_os = "macos"))]
        let source: Arc<dyn super::live_frames::FrameCaptureSource> = {
            let engine_for_apps = self.clone();
            Arc::new(super::live_frames::DriverFrameSource::new(
                move || {
                    let engine = engine_for_source.clone();
                    async move { engine.resolve_launch(super::driver::is_helper_busy()).await }
                },
                move |pid, window_id| {
                    let map = engine_for_apps
                        .live_targets
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let mut apps = Vec::new();
                    for entries in map.values() {
                        for entry in entries {
                            if entry.pid == pid && (window_id == 0 || entry.window_id == window_id)
                            {
                                let id = entry
                                    .bundle_id
                                    .as_deref()
                                    .unwrap_or(entry.app_id.as_str())
                                    .trim();
                                if !id.is_empty() {
                                    apps.push(id.to_owned());
                                }
                            }
                        }
                    }
                    apps
                },
            ))
        };
        let control = Arc::new(super::live_control::DesktopLiveControl::new(
            self.live_control_state.clone(),
            Arc::new(EngineDesktopLiveControlProvider(engine_for_control)),
        ));
        super::live_frames::LiveFramesHub::with_control(provider, source, Some(control))
    }
}

struct EngineLiveControlProvider(Arc<CuaAppEngine>);

#[async_trait]
impl super::live_frames::LiveControlProvider for EngineLiveControlProvider {
    async fn snapshot(
        &self,
        watch: &super::live_frames::PreviewFrameWatch,
    ) -> super::live_frames::LiveControlSnapshot {
        let engine = &self.0;
        let plan_mode = engine.desk.plan_mode(&watch.thread_id).await;
        let full_access = engine.desk.full_access(&watch.thread_id).await;
        let run_active = engine.desk.run_active(&watch.thread_id).await
            && engine.activity_handle().is_thread_active(&watch.thread_id);
        let person_run = engine
            .live_person_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&watch.thread_id)
            .copied()
            .unwrap_or(false);
        let target = engine.resolve_live_target(watch);
        let candidate_key = target
            .as_ref()
            .map(|t| app_key(t.bundle_id.as_deref().unwrap_or(&t.app_id)));
        let target_denied = candidate_key.as_deref().is_some_and(|key| {
            engine
                .live_denied
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&watch.thread_id)
                .is_some_and(|set| set.contains(key))
        });
        let target_revoked = candidate_key
            .as_deref()
            .is_some_and(|key| engine.desk.is_revoked_pending(&watch.thread_id, key));
        let approved_apps = if target_denied || target_revoked {
            Some(Vec::new())
        } else if full_access && person_run {
            // Privacy Rule 2: never pass an unrestricted `None` wildcard to the helper; scope
            // live frame capture strictly to the exact bound admitted target app key.
            Some(candidate_key.into_iter().collect())
        } else {
            let per_thread: Vec<String> = engine
                .live_approved
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&watch.thread_id)
                .into_iter()
                .flatten()
                .filter(|app| !engine.desk.is_revoked_pending(&watch.thread_id, app))
                .cloned()
                .collect();
            Some(per_thread)
        };
        let paused = engine.pause().is_paused();
        let emergency_stopped = engine.is_emergency_stopped();
        let session_locked = engine.is_session_locked();
        super::live_frames::LiveControlSnapshot {
            enabled: engine.is_enabled() && !plan_mode,
            frames_supported: super::status::serves(),
            emergency_stopped,
            session_locked,
            paused,
            secure_input_active: engine.is_secure_input_active(),
            private_mode_enabled: is_private_mode_enabled_from_env(),
            approved_apps,
            target,
            run_active,
        }
    }

    fn state_signal(&self) -> Arc<super::live_frames::LiveStateSignal> {
        self.0.live_frames_signal.clone()
    }

    fn target_viewport_size(
        &self,
        watch: &super::live_frames::PreviewFrameWatch,
    ) -> Option<(u32, u32)> {
        let target = self.0.resolve_live_target(watch)?;
        let bounds = self
            .0
            .live_target_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(watch.thread_id.clone(), target.pid, target.window_id))
            .copied()?;
        if !bounds.w.is_finite() || !bounds.h.is_finite() || bounds.w <= 0.0 || bounds.h <= 0.0 {
            return None;
        }
        Some((
            bounds.w.round().clamp(1.0, 16_384.0) as u32,
            bounds.h.round().clamp(1.0, 16_384.0) as u32,
        ))
    }

    fn target_cursor(
        &self,
        watch: &super::live_frames::PreviewFrameWatch,
    ) -> Option<super::live_frames::LiveFrameCursorCandidate> {
        if self.0.current_overlay_suppression().is_some() {
            return None;
        }
        let target = self.0.resolve_live_target(watch)?;
        self.0
            .overlay_bridge
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .live_cursor_for(&watch.thread_id, target.window_id)
    }
}

struct EngineDesktopLiveControlProvider(Arc<CuaAppEngine>);

#[async_trait]
impl super::live_control::DesktopLiveControlProvider for EngineDesktopLiveControlProvider {
    async fn resolve_admitted_target(
        &self,
        thread_id: &ThreadId,
    ) -> Result<
        super::live_control::AdmittedDesktopTarget,
        goat2_host_screen::screen::live_control::LiveViewControlError,
    > {
        use goat2_host_screen::screen::live_control::LiveViewControlError;
        let engine = &self.0;
        if !engine.is_enabled() {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use is turned off on this machine.",
            ));
        }
        if engine.desk.plan_mode(thread_id).await {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "Interactive desktop control is disabled in Plan mode.",
            ));
        }
        if engine.is_emergency_stopped() {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use is emergency-stopped.",
            ));
        }
        if engine.is_session_locked() {
            return Err(LiveViewControlError::new(
                "paused",
                "The computer screen is locked.",
            ));
        }
        if engine.pause().is_paused() {
            return Err(LiveViewControlError::new(
                "paused",
                "Computer use is paused while the screen is in use on the desktop.",
            ));
        }
        let secure_input = engine.is_secure_input_active();
        if secure_input {
            return Err(LiveViewControlError::new(
                "private",
                "Sensitive content is hidden in live view.",
            ));
        }
        if !cfg!(test) && !super::status::serves() && !engine.has_configured_driver() {
            return Err(LiveViewControlError::new(
                "not_supported",
                "No desktop computer-use driver is configured on this machine.",
            ));
        }
        let run_active = engine.desk.run_active(thread_id).await
            && engine.activity_handle().is_thread_active(thread_id);
        if !run_active {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use session is no longer active on this thread.",
            ));
        }
        let watch = super::live_frames::PreviewFrameWatch {
            thread_id: thread_id.clone(),
            bundle_id: None,
            target: None,
            ask: super::live_frames::ViewerAsk::clamped(None, None),
        };
        let Some(target) = engine.resolve_live_target(&watch) else {
            return Err(LiveViewControlError::new(
                "no_tab",
                "No admitted desktop app window is bound to this thread.",
            ));
        };
        if target.pid == 0 || target.pid == std::process::id() {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "This app cannot be controlled in live view.",
            ));
        }
        if super::approvals::is_excluded(&target.app_id)
            || target
                .bundle_id
                .as_deref()
                .is_some_and(super::approvals::is_excluded)
        {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "GOAT never controls this app.",
            ));
        }
        let effective_bundle = target.bundle_id.as_deref().or(Some(target.app_id.as_str()));
        let mask = super::private_mode::DisplayMaskPolicy::default_security(
            is_private_mode_enabled_from_env(),
        )
        .with_allowed_pids([target.pid]);
        match super::private_mode::evaluate_capture_privacy(
            &mask,
            u64::from(target.pid),
            effective_bundle,
            target.window_title.as_deref(),
            secure_input,
        ) {
            super::private_mode::CapturePrivacyVerdict::Allowed => {}
            super::private_mode::CapturePrivacyVerdict::Refused {
                code: "privateMode",
                ..
            } => {
                return Err(LiveViewControlError::new(
                    "private",
                    "Sensitive content is hidden in live view.",
                ));
            }
            super::private_mode::CapturePrivacyVerdict::Refused { .. } => {
                return Err(LiveViewControlError::new(
                    "not_allowed",
                    "This app is excluded from live view.",
                ));
            }
        }
        let driver_app_id = target
            .bundle_id
            .clone()
            .unwrap_or_else(|| target.app_id.clone());
        let candidate_key = app_key(&driver_app_id);
        let target_denied = engine
            .live_denied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .is_some_and(|set| set.contains(&candidate_key));
        let target_revoked = engine.desk.is_revoked_pending(thread_id, &candidate_key);
        if target_denied || target_revoked {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "Permission for this app was revoked or denied.",
            ));
        }
        let full_access = engine.desk.full_access(thread_id).await;
        let person_run = engine
            .live_person_runs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .copied()
            .unwrap_or(false);
        let explicitly_approved = engine
            .live_approved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .is_some_and(|apps| apps.contains(&candidate_key));
        if !(explicitly_approved || (full_access && person_run)) {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "This app is not approved for live view control on this thread.",
            ));
        }

        let bounds = {
            let inner = engine.inner.lock().await;
            inner
                .bound
                .iter()
                .find(|((tid, _), b)| {
                    tid == thread_id
                        && b.pid == u64::from(target.pid)
                        && b.window_id == target.window_id
                })
                .and_then(|(_, b)| {
                    b.window_bounds
                        .or(b.frames_basis)
                        .or_else(|| b.latest_screenshot.as_ref().map(|s| s.basis))
                })
        };
        if let Some(rect) = bounds {
            engine
                .live_target_bounds
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert((thread_id.clone(), target.pid, target.window_id), rect);
        } else if let Some(cached) = engine
            .live_target_bounds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(thread_id.clone(), target.pid, target.window_id))
            .copied()
        {
            return Ok(super::live_control::AdmittedDesktopTarget {
                pid: target.pid,
                window_id: target.window_id,
                app_key: candidate_key,
                driver_app_id,
                window_bounds: Some(cached),
            });
        }

        Ok(super::live_control::AdmittedDesktopTarget {
            pid: target.pid,
            window_id: target.window_id,
            app_key: candidate_key,
            driver_app_id,
            window_bounds: bounds,
        })
    }

    fn verify_sync_gates(
        &self,
        thread_id: &ThreadId,
        target: &super::live_control::AdmittedDesktopTarget,
    ) -> Result<(), goat2_host_screen::screen::live_control::LiveViewControlError> {
        use goat2_host_screen::screen::live_control::LiveViewControlError;
        let engine = &self.0;
        if !engine.is_enabled() || engine.is_emergency_stopped() {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use is stopped.",
            ));
        }
        if engine.is_session_locked() || engine.pause().is_paused() {
            return Err(LiveViewControlError::new(
                "paused",
                "Computer use is paused.",
            ));
        }
        let secure_input = engine.is_secure_input_active();
        if secure_input {
            return Err(LiveViewControlError::new(
                "private",
                "Sensitive content is hidden in live view.",
            ));
        }
        if !engine.activity_handle().is_thread_active(thread_id) {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use session is no longer active on this thread.",
            ));
        }
        let target_denied = engine
            .live_denied
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .is_some_and(|set| set.contains(&target.app_key));
        let target_revoked = engine.desk.is_revoked_pending(thread_id, &target.app_key);
        if target_denied || target_revoked {
            return Err(LiveViewControlError::new(
                "not_allowed",
                "Permission for this app was revoked or denied.",
            ));
        }
        let live_info = engine
            .live_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(thread_id)
            .and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| entry.pid == target.pid && entry.window_id == target.window_id)
                    .cloned()
            });
        let Some(live_info) = live_info else {
            return Err(LiveViewControlError::new(
                "no_tab",
                "The admitted desktop window is no longer bound to this thread.",
            ));
        };
        let effective_bundle = live_info
            .bundle_id
            .as_deref()
            .or(Some(live_info.app_id.as_str()));
        let mask = super::private_mode::DisplayMaskPolicy::default_security(
            is_private_mode_enabled_from_env(),
        )
        .with_allowed_pids([live_info.pid]);
        match super::private_mode::evaluate_capture_privacy(
            &mask,
            u64::from(live_info.pid),
            effective_bundle,
            live_info.window_title.as_deref(),
            secure_input,
        ) {
            super::private_mode::CapturePrivacyVerdict::Allowed => Ok(()),
            super::private_mode::CapturePrivacyVerdict::Refused {
                code: "privateMode",
                ..
            } => Err(LiveViewControlError::new(
                "private",
                "Sensitive content is hidden in live view.",
            )),
            super::private_mode::CapturePrivacyVerdict::Refused { .. } => Err(
                LiveViewControlError::new("not_allowed", "This app is excluded from live view."),
            ),
        }
    }

    async fn ensure_input_monitor_armed(&self) {
        let engine = &self.0;
        let deadline_ms = now_ms().saturating_add(APP_LEASE_IDLE_MS);
        engine
            .active_until
            .fetch_max(deadline_ms, std::sync::atomic::Ordering::Release);
        let mut inner = engine.inner.lock().await;
        engine.ensure_input_monitor_locked(&mut inner, true);
    }

    async fn dispatch_live_input(
        &self,
        thread_id: &ThreadId,
        target: &super::live_control::AdmittedDesktopTarget,
        conn_id: u64,
        tool: &'static str,
        args: Value,
    ) -> Result<(), goat2_host_screen::screen::live_control::LiveViewControlError> {
        use goat2_host_screen::screen::live_control::LiveViewControlError;
        let engine = &self.0;
        let check_gates = |inner: &mut Inner| -> Result<(), LiveViewControlError> {
            engine.drain_revocations(inner);
            if let Err(err) = self.verify_sync_gates(thread_id, target) {
                let host_wide_stop_or_pause = !engine.is_enabled()
                    || engine.is_emergency_stopped()
                    || engine.is_session_locked()
                    || engine.pause().is_paused();
                if host_wide_stop_or_pause {
                    engine.live_control_state.revoke_all();
                } else {
                    engine.live_control_state.revoke_thread(thread_id);
                }
                return Err(err);
            }
            if !engine.live_control_state.holds_lease(
                conn_id,
                thread_id,
                target.pid,
                target.window_id,
            ) {
                return Err(LiveViewControlError::new(
                    "not_in_control",
                    "Take control before interacting with this app.",
                ));
            }
            Ok(())
        };

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut inner = engine.inner.lock().await;
        check_gates(&mut inner)?;
        // Pass original-case `driver_app_id` so mixed-case macOS bundle IDs (`com.apple.TextEdit`)
        // match `inner.admitted` without triggering a spurious driver restart or wiping elements.
        if let Err(err) = engine
            .driver_for_thread(
                &mut inner,
                Some(&target.driver_app_id),
                Some(thread_id),
                deadline,
            )
            .await
        {
            return Err(LiveViewControlError::new(
                "not_available",
                err.message().to_owned(),
            ));
        }
        // Re-verify ALL gates after awaiting `engine.driver(...)` (TOCTOU fence).
        check_gates(&mut inner)?;
        engine.ensure_input_monitor_locked(&mut inner, true);
        let now = now_ms();
        let lease_until = now.saturating_add(APP_LEASE_IDLE_MS);
        engine
            .active_until
            .fetch_max(lease_until, std::sync::atomic::Ordering::Release);
        engine.activity_handle().touch_lease(thread_id, lease_until);
        let kinds = super::input_log::input_kinds(tool, &args);
        let call_key = format!("live_view:{}:{}:{now}", conn_id, thread_id.as_str());
        engine
            .pause()
            .agent_input_started(thread_id.as_str(), &call_key, now, &kinds);
        let span = CallSpan {
            pause: engine.pause.clone(),
            owner: thread_id.as_str().to_owned(),
            call: call_key,
        };
        let session = host_cursor_session_for_generation(inner.generation);
        let Some(driver) = inner.driver.as_ref() else {
            drop(span);
            return Err(LiveViewControlError::new(
                "not_available",
                "Computer use driver is unavailable.",
            ));
        };
        let forwarded = with_cursor_session_for(args, &session);
        let mut reply = driver
            .call_envelope(tool, forwarded.clone(), deadline)
            .await;
        drop(span);
        let mut person_stopped = engine.dispatch_embedded_daemon_signals(&inner, &reply.envelope);

        if is_driver_connection_lost(&reply.envelope)
            || inner
                .driver
                .as_ref()
                .is_some_and(CuaDriver::is_connection_lost)
        {
            engine.handle_driver_drop_locked(&mut inner).await;
            if person_stopped || engine.is_emergency_stopped() {
                return Err(LiveViewControlError::new(
                    "stopped",
                    "Computer use is stopped.",
                ));
            }
            return Err(LiveViewControlError::new(
                "not_available",
                "Computer use driver disconnected.",
            ));
        } else if !person_stopped
            && engine
                .recover_dead_session_locked(&mut inner, &reply.envelope, Some(thread_id), deadline)
                .await
                == SessionRecoveryOutcome::RevivedOnExistingTransport
            && !driver_outcome_safety(Some(tool), &reply.envelope, Some(&forwarded)).possible_commit
            && let Some(live_driver) = inner.driver.as_ref()
        {
            reply = live_driver.call_envelope(tool, forwarded, deadline).await;
            person_stopped = engine.dispatch_embedded_daemon_signals(&inner, &reply.envelope);
            if is_driver_connection_lost(&reply.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                engine.handle_driver_drop_locked(&mut inner).await;
                return Err(LiveViewControlError::new(
                    "not_available",
                    "Computer use driver disconnected.",
                ));
            }
        }
        if person_stopped || engine.is_emergency_stopped() {
            return Err(LiveViewControlError::new(
                "stopped",
                "Computer use is stopped.",
            ));
        }
        if is_driver_call_timed_out(&reply.envelope)
            || reply.envelope.get("error").is_some()
            || reply.envelope.get("result").is_none()
        {
            return Err(LiveViewControlError::new(
                "input_timeout",
                "Desktop app input timed out.",
            ));
        }
        let is_err = reply
            .envelope
            .get("result")
            .and_then(|r| r.get("isError"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_err {
            // Never echo raw `structuredContent.message` back to clients (may contain key names or
            // user input); map structured driver refusal codes to static host messages.
            let code = reply
                .envelope
                .get("result")
                .and_then(|r| r.get("structuredContent"))
                .and_then(|s| s.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("");
            return match code {
                "secure_input_active" | "private_mode" => {
                    engine.live_control_state.revoke_thread(thread_id);
                    Err(LiveViewControlError::new(
                        "private",
                        "Sensitive content is hidden in live view.",
                    ))
                }
                "aborted_by_user" | "emergency_stopped" => {
                    engine.live_control_state.revoke_all();
                    Err(LiveViewControlError::new(
                        "stopped",
                        "Computer use was stopped.",
                    ))
                }
                "screen_locked" => {
                    engine.live_control_state.revoke_all();
                    Err(LiveViewControlError::new(
                        "paused",
                        "The computer screen is locked.",
                    ))
                }
                "window_geometry_changed" | "window_gone" | "stale_reference" => Err(
                    LiveViewControlError::new("stale_reference", "Desktop window moved or closed."),
                ),
                _ => Err(LiveViewControlError::new(
                    "input_failed",
                    "Desktop app rejected the input.",
                )),
            };
        }
        Ok(())
    }

    async fn probe_editable(
        &self,
        thread_id: &ThreadId,
        target: &super::live_control::AdmittedDesktopTarget,
        x: f64,
        y: f64,
    ) -> bool {
        let inner = self.0.inner.lock().await;
        let Some((_, bound)) = inner.bound.iter().find(|((tid, _), b)| {
            tid == thread_id && b.pid == u64::from(target.pid) && b.window_id == target.window_id
        }) else {
            return false;
        };
        let (Some(frames), Some(elements)) =
            (bound.frames.as_ref(), bound.elements_by_token.as_ref())
        else {
            return false;
        };
        // Fail closed when window basis is unknown rather than comparing window-local points
        // against screen-absolute AX frames.
        let Some(basis) = bound
            .frames_basis
            .or(bound.window_bounds)
            .or(target.window_bounds)
        else {
            return false;
        };
        let (abs_x, abs_y) = (basis.x + x, basis.y + y);
        let mut found_editable = false;
        for (token, placed) in frames.iter() {
            let rect = placed.frame;
            if abs_x >= rect.x
                && abs_x <= rect.x + rect.w
                && abs_y >= rect.y
                && abs_y <= rect.y + rect.h
                && let Some(elem) = elements.get(token)
            {
                // Fail closed if ANY containing element at this point is a secure text field,
                // even when nested inside a broader editable container.
                if elem.role.eq_ignore_ascii_case("AXSecureTextField")
                    || elem.subrole.eq_ignore_ascii_case("AXSecureTextField")
                {
                    return false;
                }
                if elem.editable {
                    found_editable = true;
                }
            }
        }
        found_editable
    }
}

fn is_valid_driver_executable(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

/// Evaluates cross-OS (non-macOS) readiness from the resolved executable path and live
/// `permissions::probe_platform_preflight` diagnostics, failing closed on missing/invalid
/// executables or any blocking preflight condition.
fn evaluate_non_macos_readiness(
    executable: Option<&std::path::Path>,
    preflight: &super::permissions::PlatformPreflightDiagnostics,
) -> AppReadiness {
    let Some(exe) = executable else {
        return AppReadiness::NotReady {
            code: "computer_use_driver_missing",
            next_step: "Install a GOAT 2 build that includes computer use.",
        };
    };
    if !is_valid_driver_executable(exe) {
        return AppReadiness::NotReady {
            code: "computer_use_driver_missing",
            next_step: "Install a GOAT 2 build that includes computer use.",
        };
    }
    if preflight.has_blocking() {
        let missing_uia = preflight
            .blocking_issues
            .iter()
            .any(|issue| issue.contains("cua-driver-uia.exe"));
        return if missing_uia {
            AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                next_step: "Reinstall a complete GOAT 2 build so the Windows UI Automation helper sits beside the driver, then make a new request.",
            }
        } else {
            AppReadiness::NotReady {
                code: "computer_use_unavailable",
                next_step: "Start GOAT 2 inside an interactive desktop session with display access configured, then make a new request.",
            }
        };
    }
    AppReadiness::Ready
}

/// Validates an app identity string for `goat-cu` `BatchScope::parse` (`app_scope.apps`):
/// either a canonical absolute POSIX/Windows executable path or a bundle/package ID without
/// path separators or whitespace.
fn is_valid_batch_scope_identity(text: &str) -> bool {
    if text.is_empty() || text.trim() != text {
        return false;
    }
    if let Some(rest) = text.strip_prefix('/') {
        return !rest.is_empty()
            && !rest.ends_with('/')
            && rest
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
    }
    let bytes = text.as_bytes();
    let is_windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let is_windows_unc = text.starts_with("\\\\") && text.len() > 2;
    if is_windows_drive || is_windows_unc {
        let rest = if is_windows_drive {
            &text[3..]
        } else {
            &text[2..]
        };
        return !rest.is_empty()
            && !rest.ends_with(['\\', '/'])
            && rest
                .split(['\\', '/'])
                .all(|part| !part.is_empty() && part != "." && part != "..");
    }
    !text.contains(['/', '\\']) && !text.chars().any(char::is_whitespace)
}

#[async_trait]
impl AppEngine for CuaAppEngine {
    async fn is_plan_mode(&self, thread: &ThreadId) -> bool {
        self.desk.plan_mode(thread).await
    }

    async fn readiness(&self, _thread: &ThreadId) -> AppReadiness {
        if !self.is_enabled() {
            return AppReadiness::NotReady {
                code: "computer_use_disabled",
                next_step: "Computer use is turned off in Settings > Permissions. Turn it on to let agents use desktop apps.",
            };
        }
        if self.is_emergency_stopped() {
            return AppReadiness::NotReady {
                code: "computer_use_emergency_stopped",
                next_step: "Stopped computer use (Esc). Resume computer use explicitly before making a new request.",
            };
        }
        if self.is_session_locked() {
            return AppReadiness::NotReady {
                code: "screen_locked",
                next_step: "The screen is locked. Ask the person to unlock the screen, then observe and call again.",
            };
        }
        if !super::status::serves() {
            let cached_ready = self.ready.lock().expect("ready cache").clone();
            if let Some((at, ready)) = cached_ready.as_ref()
                && at.elapsed() < READY_FOR
            {
                return ready.clone();
            }
            let (probe, _diagnostic) = self.resolve_probe().await;
            let configured = probe.or_else(|| self.launch.clone());
            let exe = configured.as_ref().map(|c| c.executable.clone());
            let preflight = if exe.as_deref().is_some_and(is_valid_driver_executable) {
                let exe_for_probe = exe.clone();
                match tokio::task::spawn_blocking(move || {
                    super::permissions::probe_platform_preflight(exe_for_probe.as_deref(), None)
                })
                .await
                {
                    Ok(diag) => diag,
                    Err(_) => {
                        let mut failed =
                            super::permissions::PlatformPreflightDiagnostics::default();
                        failed
                            .blocking_issues
                            .push("Platform preflight probe task failed.".to_owned());
                        failed
                    }
                }
            } else {
                super::permissions::PlatformPreflightDiagnostics::default()
            };
            let ready = evaluate_non_macos_readiness(exe.as_deref(), &preflight);
            if ready == AppReadiness::Ready {
                let escape_avail = self
                    .escape_tap_available
                    .load(std::sync::atomic::Ordering::Acquire)
                    || Self::host_escape_tap_available();
                self.update_escape_tap_available(escape_avail);
                self.grants_missing
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                if self.is_stop_fenced() {
                    self.confirm_driver_recovery().await;
                }
            }
            *self.ready.lock().expect("ready cache") =
                Some((std::time::Instant::now(), ready.clone()));
            return ready;
        }
        let cached_ready = self.ready.lock().expect("ready cache").clone();
        if let Some((at, ready)) = cached_ready.as_ref()
            && at.elapsed() < READY_FOR
        {
            return ready.clone();
        }
        // Always re-probe TCC grants once `READY_FOR` expires (never bypass indefinitely while a
        // driver is running) so mid-session TCC revocation is caught promptly.
        let (probe, diagnostic) = self.resolve_probe().await;
        if probe.is_none() && self.launch.is_none() {
            return AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                next_step: "Install a GOAT 2 build that includes computer use.",
            };
        }
        let has_helper = probe.as_ref().and_then(|l| l.helper.as_ref()).is_some();
        let probed = super::status::read_with_meta_and_input_monitoring(
            probe,
            self.is_enabled(),
            diagnostic,
        )
        .await;
        let escape_avail = if has_helper {
            probed.input_monitoring.unwrap_or(false)
        } else {
            probed
                .input_monitoring
                .unwrap_or_else(Self::host_escape_tap_available)
        };
        self.update_escape_tap_available(escape_avail);
        let answer = probed.permissions;
        use goat2_contracts::ComputerUseReadiness as R;
        if answer.state == R::Ready {
            self.grants_missing
                .store(false, std::sync::atomic::Ordering::SeqCst);
            if self.is_stop_fenced() {
                self.confirm_driver_recovery().await;
            }
        }
        let ready = match answer.state {
            R::Ready => AppReadiness::Ready,
            // Through the helper a call asks the person and waits for the grants (returning needs_human).
            R::PermissionMissing if has_helper => {
                self.grants_missing
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                AppReadiness::Ready
            }
            R::PermissionMissing => AppReadiness::NotReady {
                code: "computer_use_permission_missing",
                next_step: "Open System Settings > Privacy & Security, turn on Accessibility and Screen Recording for GOAT 2, quit and reopen it, then make a new request.",
            },
            R::HelperUnreachable => {
                self.grants_missing
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                AppReadiness::NotReady {
                    code: "computer_use_helper_unreachable",
                    next_step: "Helper did not answer. Quit and reopen GOAT 2, then check again.",
                }
            }
            R::IdentityUnverified => AppReadiness::NotReady {
                code: "computer_use_identity_unverified",
                next_step: "Use computer use from the GOAT 2 app itself (not from a terminal), then make a new request.",
            },
            _ => AppReadiness::NotReady {
                code: "computer_use_unavailable",
                next_step: "Quit and reopen GOAT 2, then make a new request.",
            },
        };
        *self.ready.lock().expect("ready cache") = Some((std::time::Instant::now(), ready.clone()));
        ready
    }

    async fn call(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        args: Value,
    ) -> Result<AppReply, AppError> {
        let (pre_bundle, pre_window) = self.resolve_audit_target(&ctx, None);
        let attempt = super::audit_log::Record::new(&ctx, method, None, false, None);
        let desk = self.desk.clone();
        let attempt_res = tokio::task::spawn_blocking(move || desk.audit(&attempt))
            .await
            .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
        self.publish_activity();
        if let Err(err) = attempt_res {
            tracing::error!(
                target: "goat2_host::cua",
                audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                io_kind = ?err.kind(),
                "computer audit attempt write failed"
            );
            if method.is_effecting() && method != AppMethod::EndForeground {
                return Err(not_sent(
                    "computer_audit_unavailable",
                    "Computer use audit is unavailable.",
                    "Check the host data directory and try again.",
                ));
            }
        }
        // Measure action duration starting after the pre-audit write completes, and separate any
        // cold driver resolve/startup latency recorded inside `driver()`.
        let action_started = std::time::Instant::now();
        let result = self.call_inner(ctx.clone(), method, args.clone()).await;
        let resolve_ms = self
            .inner
            .try_lock()
            .ok()
            .and_then(|mut inner| inner.last_driver_resolve_ms.take());
        let effect = match &result {
            Ok(reply) => reply.effect,
            Err(error) => error.effect(),
        };
        let is_ok_unknown = matches!(&result, Ok(reply) if reply.effect == Effect::Unknown);
        let action_elapsed_ms = action_started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let duration_ms = match resolve_ms {
            Some(r) => action_elapsed_ms.saturating_sub(r),
            None => action_elapsed_ms,
        };
        let mut terminal = super::audit_log::Record::new(
            &ctx,
            method,
            Some(effect),
            result.is_ok(),
            Some(duration_ms),
        );
        if let Some(r) = resolve_ms {
            terminal.set_resolve_ms(Some(r));
        }
        // Attempts and `Ok(Effect::Unknown)` stay privacy-clean without target identifiers;
        // every other terminal record (including ALL refusals and errors) carries resolved target
        // `bundle` and `window` (`DF-805`).
        if !is_ok_unknown {
            let (post_bundle, post_window) = self.resolve_audit_target(&ctx, result.as_ref().ok());
            terminal.set_window(post_window.or(pre_window));
            terminal.set_bundle(post_bundle.or(pre_bundle).as_deref());
        }
        match &result {
            Ok(reply) => {
                let category = reply.value.get("category").and_then(Value::as_str);
                let refusal_obj = reply.value.get("refusal").and_then(Value::as_object);
                if category == Some("refused")
                    && refusal_obj
                        .and_then(|r| r.get("recoverable"))
                        .and_then(Value::as_bool)
                        == Some(true)
                {
                    let code = refusal_obj
                        .and_then(|r| r.get("code"))
                        .and_then(Value::as_str)
                        .unwrap_or("driver_refused");
                    let raw_code = refusal_obj
                        .and_then(|r| r.get("refusalCode"))
                        .and_then(Value::as_str);
                    terminal.mark_refused_recoverable(code, raw_code);
                } else {
                    if category == Some("confirmed") && reply.effect == Effect::Started {
                        terminal.mark_completed();
                    }
                    terminal.classify(None);
                }
            }
            Err(error) => {
                terminal.classify(Some(error));
            }
        }
        let desk = self.desk.clone();
        let terminal_res = tokio::task::spawn_blocking(move || desk.audit(&terminal))
            .await
            .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
        self.publish_activity();
        if let Err(err) = terminal_res {
            tracing::error!(
                target: "goat2_host::cua",
                audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                io_kind = ?err.kind(),
                "computer audit outcome write failed"
            );
            if method.is_effecting()
                && (effect.may_have_landed()
                    || (method == AppMethod::EndForeground && result.is_ok()))
            {
                return Err(AppError::new(
                    "computer_audit_outcome_unknown",
                    "The action may have completed but its audit record failed.",
                    Effect::Unknown,
                ));
            }
        }
        result
    }

    async fn preflight_batch(
        &self,
        calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<(u64, AppError)>> {
        if calls.len() < 2 {
            return None;
        }
        let earliest_deadline = calls
            .iter()
            .map(|(ctx, _, _)| ctx.deadline)
            .min()
            .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(5));
        let Ok(mut inner_guard) =
            tokio::time::timeout_at(earliest_deadline, self.inner.lock()).await
        else {
            return None;
        };
        let inner = &mut *inner_guard;

        let strict_guards = self.strict_input_guards();
        // First ensure each bound window exists and sync its `strict_input_guards` policy, then
        // inspect ALL browser-surface batch members atomically (`DF-410`, `DF-411`).
        let mut stripped_batch_args: Vec<(usize, &'static str, Map<String, Value>)> =
            Vec::with_capacity(calls.len());
        let empty_map = Map::new();
        for (idx, (ctx, method, raw_args)) in calls.iter().enumerate() {
            let tool_name = match method {
                AppMethod::InvokeMenu => "invoke_menu",
                AppMethod::SelectText => "select_text",
                AppMethod::Hover => "move_cursor",
                other => match input_tool(*other) {
                    Some(t) => t,
                    None => continue,
                },
            };
            if let Ok(bound) = Self::bound_window(inner, ctx) {
                bound.apply_input_guard_policy(Some(strict_guards));
            }
            let mut args_map = raw_args
                .as_object()
                .cloned()
                .unwrap_or_else(|| empty_map.clone());
            args_map.remove("batch");
            args_map.remove("targetRef");
            stripped_batch_args.push((idx, tool_name, args_map));
        }
        {
            let batch_members: Vec<(usize, Option<&BoundWindow>, &str, &Map<String, Value>)> =
                stripped_batch_args
                    .iter()
                    .map(|(idx, tool_name, args_map)| {
                        let bound =
                            Self::bound_key(&calls[*idx].0).and_then(|k| inner.bound.get(&k));
                        (*idx, bound, *tool_name, args_map)
                    })
                    .collect();
            let resolve_batch =
                |idx: usize, el: &Map<String, Value>, b: &BoundWindow| -> Option<String> {
                    let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                    let element = super::desktop::observations::ElementRef {
                        id: text("id"),
                        target_id: text("targetId"),
                        observation_id: text("observationId"),
                        surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                    };
                    if element.target_id != b.target_id || element.surface_generation != b.epoch {
                        return None;
                    }
                    inner
                        .observations
                        .get(&calls[idx].0.thread)?
                        .index
                        .resolve_element(&element)
                        .map(str::to_owned)
                };
            if let Some((idx, err)) =
                super::desktop::browser_surface::group_refusal_batch(&batch_members, &resolve_batch)
            {
                let halted = calls[idx].0.call_id;
                return Some(
                    calls
                        .iter()
                        .enumerate()
                        .map(|(i, (c, _, _))| {
                            if i == idx {
                                (c.call_id, err.clone())
                            } else {
                                let sib = fail(
                                    "not_run",
                                    format!(
                                        "Call {halted} in this cell failed, so this call did not run. Observe in a new cell before acting again."
                                    ),
                                );
                                (c.call_id, app_error(&sib))
                            }
                        })
                        .collect(),
                );
            }
        }

        // Prepare each member's tool name, stripped args, and bound window facts.
        struct PreparedBatchMember {
            call_id: u64,
            member: super::desktop::input_plan::BatchMember,
            app_id: String,
            bundle_id: Option<String>,
            last_clicked_table_cell: Option<Value>,
            strict_input_guards: Option<bool>,
        }

        let mut prepared: Vec<Result<PreparedBatchMember, (u64, ScreenRunError)>> =
            Vec::with_capacity(calls.len());
        let mut target_pids: Vec<(u64, i64)> = Vec::new();
        for (idx, tool_name, raw_args_map) in &stripped_batch_args {
            let (ctx, _, _) = &calls[*idx];
            let mut args_map = match normalize_input_forwarding(tool_name, raw_args_map) {
                Ok((norm, _)) => norm,
                Err(err) => {
                    prepared.push(Err((ctx.call_id, *err)));
                    continue;
                }
            };
            // `normalize_input_forwarding` already validated `holdMs` for `driver_versions_for_input`.
            if *tool_name == "press_key" {
                args_map.remove("holdMs");
            }
            let key = Self::bound_key(ctx);
            let bound = key.as_ref().and_then(|k| inner.bound.get(k));
            let obs = inner.observations.get(&ctx.thread);
            let resolve = |el: &Map<String, Value>, b: &BoundWindow| -> Option<String> {
                let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                let element = super::desktop::observations::ElementRef {
                    id: text("id"),
                    target_id: text("targetId"),
                    observation_id: text("observationId"),
                    surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                };
                if element.target_id != b.target_id || element.surface_generation != b.epoch {
                    return None;
                }
                obs?.index.resolve_element(&element).map(str::to_owned)
            };
            match inspect_batch_member(
                tool_name,
                &args_map,
                bound,
                cfg!(target_os = "macos"),
                &resolve,
            ) {
                Ok(member) => {
                    let b = bound.expect("inspect_batch_member requires bound");
                    if !target_pids.iter().any(|(p, _)| *p == b.pid) {
                        target_pids.push((b.pid, deadline_ms(ctx.deadline)));
                    }
                    prepared.push(Ok(PreparedBatchMember {
                        call_id: ctx.call_id,
                        member,
                        app_id: b.app_id.clone(),
                        bundle_id: b.bundle_id.clone(),
                        last_clicked_table_cell: b.last_clicked_table_cell.clone(),
                        strict_input_guards: b.strict_input_guards,
                    }));
                }
                Err(err) => {
                    prepared.push(Err((ctx.call_id, *err)));
                }
            }
        }

        if prepared.is_empty() {
            return None;
        }

        let refused = preflight_desktop_batch(
            &prepared,
            |entry| match entry {
                Ok(m) => Ok((
                    m.call_id,
                    GuardInput {
                        method: &m.member.method,
                        args: &m.member.args,
                        app_id: &m.app_id,
                        bundle_id: m.bundle_id.as_deref(),
                        element_token: m.member.element_token.as_deref(),
                        element: m.member.element.as_ref(),
                        placed: m.member.placed,
                        window_bounds: m.member.window_bounds,
                        last_clicked_table_cell: m.last_clicked_table_cell.as_ref(),
                        drag_endpoints: None,
                        strict: m.strict_input_guards,
                    },
                )),
                Err((_, err)) => Err(Box::new(err.clone())),
            },
            |entry| match entry {
                Ok(m) => m.call_id,
                Err((id, _)) => *id,
            },
        );
        if let Some(errors) = refused {
            return Some(
                errors
                    .into_iter()
                    .map(|(id, err)| (id, app_error(&err)))
                    .collect(),
            );
        }

        // Mark all preflighted browser-group calls so `call_inner` does not re-refuse verified
        // native browser dialog batches one-by-one (`DF-410`).
        if inner.preflighted_browser_groups.len() >= 1024 {
            inner.preflighted_browser_groups.clear();
        }
        for (ctx, _, _) in calls {
            inner.preflighted_browser_groups.insert((
                ctx.thread.clone(),
                ctx.cell_id.clone(),
                ctx.call_id,
            ));
        }

        // Seed and persist the cell's `CellWindowTracker` baseline when a driver is active.
        if let Some((first_ctx, _, _)) = calls.first()
            && inner
                .driver
                .as_ref()
                .is_some_and(|d| !d.is_connection_lost())
        {
            let tracker_key = (first_ctx.thread.clone(), first_ctx.cell_id.clone());
            if inner.cell_trackers.len() >= 256 && !inner.cell_trackers.contains_key(&tracker_key) {
                inner.cell_trackers.clear();
            }
            let pid_baselines: Vec<(u64, i64, bool, Option<Vec<WindowEntry>>)> = target_pids
                .into_iter()
                .map(|(pid, dl_ms)| {
                    let cached = inner
                        .bound_windows_cache
                        .get(&(first_ctx.thread.clone(), pid));
                    let bound_in_cell = cached.is_some_and(|(cell, _)| cell == &first_ctx.cell_id);
                    let windows = cached.map(|(_, w)| w.clone());
                    (pid, dl_ms, bound_in_cell, windows)
                })
                .collect();
            let Inner {
                driver,
                cell_trackers,
                ..
            } = inner;
            if let Some(driver) = driver.as_ref() {
                let via = DriverEvidenceVia {
                    engine: self,
                    driver,
                };
                let tracker = cell_trackers.entry(tracker_key).or_default();
                for (pid, dl_ms, bound_in_cell, windows) in pid_baselines {
                    let _ = seed_batch_baseline(
                        &via,
                        tracker,
                        pid,
                        true,
                        bound_in_cell,
                        windows.as_deref(),
                        dl_ms,
                        1500,
                    )
                    .await;
                    if self.is_emergency_stopped() {
                        return Some(
                            calls
                                .iter()
                                .map(|(c, _, _)| (c.call_id, Self::emergency_stopped_error()))
                                .collect(),
                        );
                    }
                }
            }
        }
        None
    }

    /// C3 fast-path: batches a preflighted same-target `Promise.all` group of `PressKey` calls
    /// into a single `run_steps` driver RPC (reusing one macOS key-window lease across steps),
    /// returning one outcome per call in exact order, or `None` to fall back to sequential `call`.
    async fn call_press_key_batch(
        &self,
        calls: &[(AppCallCtx, Value)],
    ) -> Option<Vec<Result<AppReply, AppError>>> {
        const MAX_RUN_STEPS: usize = 64;
        if calls.len() < 2 || calls.len() > MAX_RUN_STEPS {
            return None;
        }
        let first_ctx = &calls[0].0;
        let first_binding = first_ctx.binding.filter(|b| b.pid > 0 && b.window_id > 0)?;
        let first_key = Self::bound_key(first_ctx)?;
        if !calls.iter().all(|(ctx, args)| {
            ctx.thread == first_ctx.thread
                && ctx.run_id == first_ctx.run_id
                && ctx.cell_id == first_ctx.cell_id
                && ctx.binding == Some(first_binding)
                && Self::bound_key(ctx).as_ref() == Some(&first_key)
                && args.as_object().is_some_and(|map| {
                    map.get("verify") != Some(&Value::Bool(true))
                        && !requests_foreground_delivery(map)
                        && !map.contains_key("elementRef")
                        && !map.contains_key("selector")
                        && !map.contains_key("x")
                        && !map.contains_key("y")
                        && !map.contains_key("point")
                })
        }) {
            return None;
        }
        let run = (first_ctx.thread.clone(), first_ctx.run_id.clone());
        let pre_pid = u32::try_from(first_binding.pid).ok();
        if !self.is_enabled()
            || self.is_emergency_stopped()
            || self.pause().is_paused()
            || self.is_session_locked()
            || self.is_stop_fenced()
            || self.is_plan_mode(&first_ctx.thread).await
            || self.live_control_state.is_thread_pid_or_app_controlled(
                &first_ctx.thread,
                pre_pid,
                None,
            )
            || self
                .declined
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&run)
            || self
                .grants_missing
                .load(std::sync::atomic::Ordering::SeqCst)
            || self
                .prompted
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&run)
            || self
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return None;
        }
        let earliest_deadline = calls
            .iter()
            .map(|(ctx, _)| ctx.deadline)
            .min()
            .unwrap_or(first_ctx.deadline);
        let Ok(mut inner_guard) =
            tokio::time::timeout_at(earliest_deadline, self.inner.lock()).await
        else {
            return None;
        };
        let inner = &mut *inner_guard;

        // Post-lock re-checks matching `call_inner`: fall back to sequential `call` whenever any
        // safety gate, revocation, or restart condition needs full sequential handling.
        if self.desk.plan_mode(&first_ctx.thread).await
            || !self.is_enabled()
            || self.is_emergency_stopped()
            || self.pause().is_paused()
            || self.is_session_locked()
            || self.is_stop_fenced()
            || inner.unconfirmed_stop_fence
            || self
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
            || self
                .grants_missing
                .load(std::sync::atomic::Ordering::SeqCst)
            || self
                .declined
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&run)
            || self
                .prompted
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&run)
        {
            return None;
        }
        self.drain_revocations(inner);

        let (app_identity, target_pid, target_window_id) = {
            let Ok(bound) = Self::bound_window(inner, first_ctx) else {
                return None;
            };
            if bound.is_windowless() {
                return None;
            }
            let identity = bound
                .bundle_id
                .as_deref()
                .filter(|s| is_valid_batch_scope_identity(s))?
                .to_owned();
            (identity, bound.pid, bound.window_id)
        };
        if self.live_control_state.is_thread_pid_or_app_controlled(
            &first_ctx.thread,
            u32::try_from(target_pid).ok(),
            Some(&app_identity),
        ) {
            return None;
        }

        // Re-verify `browser_surface::group_refusal_for` for any step not already cleared by
        // `preflight_batch`, without removing preflight entries until we commit.
        {
            let bound = inner.bound.get(&first_key)?;
            let obs = inner.observations.get(&first_ctx.thread);
            let resolve = |el: &Map<String, Value>, b: &BoundWindow| -> Option<String> {
                let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                let element = super::desktop::observations::ElementRef {
                    id: text("id"),
                    target_id: text("targetId"),
                    observation_id: text("observationId"),
                    surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                };
                if element.target_id != b.target_id || element.surface_generation != b.epoch {
                    return None;
                }
                obs?.index.resolve_element(&element).map(str::to_owned)
            };
            for (ctx, raw_args) in calls {
                let preflighted = inner.preflighted_browser_groups.contains(&(
                    ctx.thread.clone(),
                    ctx.cell_id.clone(),
                    ctx.call_id,
                ));
                if !preflighted
                    && let Some(args_map) = raw_args.as_object()
                    && super::desktop::browser_surface::group_refusal_for(
                        bound,
                        "press_key",
                        args_map,
                        &resolve,
                    )
                    .is_some()
                {
                    return None;
                }
            }
        }

        // Pre-validate every step on a scratch `BoundWindow` with `tracker = None` so falling back
        // to sequential `call` never leaves speculative mutations on `bound` or `cell_trackers`.
        let strict_guards = self.strict_input_guards();
        let driver_ver_hint = inner
            .driver
            .as_ref()
            .map(|d| d.version().to_owned())
            .unwrap_or_else(|| super::pin::DRIVER_VERSION.to_owned());
        {
            let bound = inner.bound.get(&first_key)?;
            let mut scratch = bound.clone();
            scratch.apply_input_guard_policy(Some(strict_guards));
            let obs = inner.observations.get(&first_ctx.thread);
            let resolve = |el: &Map<String, Value>, b: &BoundWindow| -> Option<String> {
                let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                let element = super::desktop::observations::ElementRef {
                    id: text("id"),
                    target_id: text("targetId"),
                    observation_id: text("observationId"),
                    surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                };
                if element.target_id != b.target_id || element.surface_generation != b.epoch {
                    return None;
                }
                obs?.index.resolve_element(&element).map(str::to_owned)
            };
            for (_ctx, raw_args) in calls {
                let mut args_map = raw_args.as_object()?.clone();
                args_map.remove("batch");
                args_map.remove("targetRef");
                let (normalized, _forwarding_opts) =
                    normalize_input_forwarding("press_key", &args_map).ok()?;
                prepare_desktop_input(
                    "press_key",
                    &normalized,
                    &mut scratch,
                    &resolve,
                    None,
                    driver_versions_for_input(&driver_ver_hint),
                )
                .ok()?;
            }
        }

        if self
            .approved(inner, first_ctx, &app_identity)
            .await
            .is_err()
        {
            return None;
        }
        if self
            .driver_for_thread(
                inner,
                Some(&app_identity),
                Some(&first_ctx.thread),
                earliest_deadline,
            )
            .await
            .is_err()
        {
            return None;
        }
        let driver_ver = inner
            .driver
            .as_ref()
            .map(|d| d.version().to_owned())
            .unwrap_or_else(|| super::pin::DRIVER_VERSION.to_owned());

        // Fail-closed pre-attempt `desk.audit` for every step before mutating state or sending
        // `run_steps` (matching `AppEngine::call` for effecting methods).
        for (ctx, _) in calls {
            let attempt =
                super::audit_log::Record::new(ctx, AppMethod::PressKey, None, false, None);
            let desk = self.desk.clone();
            let attempt_res = tokio::task::spawn_blocking(move || desk.audit(&attempt))
                .await
                .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
            self.publish_activity();
            if let Err(err) = attempt_res {
                tracing::error!(
                    target: "goat2_host::cua",
                    audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                    io_kind = ?err.kind(),
                    "computer audit attempt write failed in press_key batch"
                );
                let mut out = Vec::with_capacity(calls.len());
                for _ in 0..calls.len() {
                    out.push(Err(not_sent(
                        "computer_audit_unavailable",
                        "Computer use audit is unavailable.",
                        "Check the host data directory and try again.",
                    )));
                }
                return Some(out);
            }
        }

        let action_started = std::time::Instant::now();
        let _in_flight = InFlightGuard::enter(
            &self.in_flight_calls,
            &self.in_flight_threads,
            first_ctx.thread.clone(),
            self.activity_handle(),
        );
        let cursor_target = {
            let bound = inner.bound.get(&first_key);
            Self::app_cursor_target(first_ctx, bound)
        };
        let _cursor_guard = if self.is_emergency_stopped()
            || self.pause().is_paused()
            || self.is_stop_fenced()
        {
            None
        } else {
            if let Some(bound) = inner.bound.get(&first_key)
                && cursor_target.is_some()
                && bound.window_id > 0
            {
                self.bind_overlay_target(
                    first_ctx,
                    bound.window_id,
                    bound.pid,
                    &app_identity,
                    Some(bound),
                );
            }
            match (self.cursor_phases(), cursor_target.as_ref()) {
                (Some(phases), Some(target)) => {
                    self.remember_cursor_target(target);
                    Some(phases.track(
                        target,
                        CallKey::Text(format!("{}\u{0}{}", first_ctx.cell_id, first_ctx.call_id)),
                    ))
                }
                _ => None,
            }
        };
        self.activity_handle().touch_session(&first_ctx.thread);
        if let Ok(pid32) = u32::try_from(target_pid) {
            self.promote_live_target(&first_ctx.thread, pid32, target_window_id);
        }

        for (ctx, _) in calls {
            inner.preflighted_browser_groups.remove(&(
                ctx.thread.clone(),
                ctx.cell_id.clone(),
                ctx.call_id,
            ));
        }

        let tracker_key = (first_ctx.thread.clone(), first_ctx.cell_id.clone());
        let mut steps: Vec<Value> = Vec::with_capacity(calls.len());
        {
            let Inner {
                bound: bound_map,
                observations,
                cell_trackers,
                ..
            } = inner;
            let bound = bound_map.get_mut(&first_key)?;
            bound.apply_input_guard_policy(Some(strict_guards));
            let tracker = cell_trackers.entry(tracker_key).or_default();
            let obs = observations.get(&first_ctx.thread);
            let resolve = |el: &Map<String, Value>, b: &BoundWindow| -> Option<String> {
                let text = |k: &str| el.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                let element = super::desktop::observations::ElementRef {
                    id: text("id"),
                    target_id: text("targetId"),
                    observation_id: text("observationId"),
                    surface_generation: el.get("surfaceGeneration").and_then(Value::as_u64)?,
                };
                if element.target_id != b.target_id || element.surface_generation != b.epoch {
                    return None;
                }
                obs?.index.resolve_element(&element).map(str::to_owned)
            };
            for (_ctx, raw_args) in calls {
                let mut args_map = raw_args.as_object()?.clone();
                args_map.remove("batch");
                args_map.remove("targetRef");
                let (normalized, forwarding_opts) =
                    normalize_input_forwarding("press_key", &args_map).ok()?;
                let prepared = prepare_desktop_input(
                    "press_key",
                    &normalized,
                    bound,
                    &resolve,
                    Some(tracker),
                    driver_versions_for_input(&driver_ver),
                )
                .ok()?;
                let mut forwarded_step = prepared.forwarded;
                apply_input_forwarding("press_key", &forwarding_opts, &mut forwarded_step);
                steps.push(json!({
                    "tool": "press_key",
                    "args": Value::Object(forwarded_step),
                }));
            }
        }
        let run_steps_payload = json!({
            "pid": target_pid,
            "window_id": target_window_id,
            "app_scope": {
                "apps": [app_identity.clone()],
                "delivery": "background",
            },
            "verify": "checkpoint",
            "steps": steps,
        });
        let not_run_sibling = || {
            not_sent(
                "not_run",
                "An earlier step in this batch failed, so this step did not run.",
                "Observe in a new cell before acting again.",
            )
        };
        let unknown_sibling = || {
            AppError::new(
                "unknown_outcome",
                "The batched input may have partially or fully landed; observe before acting.",
                Effect::Unknown,
            )
        };

        let mut outcomes: Vec<Result<AppReply, AppError>> = match self
            .send_input_raw(
                inner,
                first_ctx,
                &first_key,
                "run_steps",
                run_steps_payload.clone(),
                &app_identity,
                None,
            )
            .await
        {
            Err(err) => {
                let step0_may_have_landed = err.effect().may_have_landed();
                let mut out = Vec::with_capacity(calls.len());
                out.push(Err(err));
                for _ in 1..calls.len() {
                    if step0_may_have_landed {
                        out.push(Err(unknown_sibling()));
                    } else {
                        out.push(Err(not_run_sibling()));
                    }
                }
                out
            }
            Ok(envelope) => {
                let structured = driver_value(&envelope);
                let step_reports = structured
                    .and_then(|v| v.get("steps"))
                    .and_then(Value::as_array);
                let failed_step = structured
                    .and_then(|v| v.get("failed_step"))
                    .and_then(Value::as_u64)
                    .map(|n| n as usize);
                let ok_step_reply = |idx: usize| -> AppReply {
                    let mut result_val = json!({
                        "stepIndex": idx,
                    });
                    if let Some(report) = step_reports.and_then(|arr| arr.get(idx))
                        && let Some(ms) = report
                            .get("ms")
                            .or_else(|| report.get("duration_ms"))
                            .and_then(Value::as_u64)
                    {
                        result_val["stepDurationMs"] = json!(ms);
                    }
                    AppReply {
                        value: json!({
                            "category": "confirmed",
                            "result": result_val,
                            "warnings": [],
                            "evidence": ["run_steps:batch_press_key"],
                        }),
                        effect: Effect::Started,
                        image: None,
                    }
                };
                if let Some(mut top_err) =
                    driver_error(&envelope, Some("run_steps"), Some(&run_steps_payload))
                {
                    if let Some(fail_idx) = failed_step.filter(|i| *i < calls.len()) {
                        let mut out = Vec::with_capacity(calls.len());
                        for i in 0..fail_idx {
                            out.push(Ok(ok_step_reply(i)));
                        }
                        let step_report = step_reports.and_then(|arr| arr.get(fail_idx));
                        let step_envelope = step_report
                            .map(|rep| {
                                json!({
                                    "status": "settled",
                                    "result": {
                                        "isError": true,
                                        "structuredContent": rep,
                                    }
                                })
                            })
                            .unwrap_or_else(|| envelope.clone());
                        let mut step_err = driver_error(&step_envelope, Some("press_key"), None)
                            .unwrap_or(top_err);
                        if can_pass_through_refusal(
                            "press_key",
                            &step_envelope,
                            &json!({}),
                            &step_err,
                        ) {
                            out.push(Ok(refused_app_reply(&step_envelope, &step_err)));
                        } else {
                            if driver_outcome_safety(Some("press_key"), &step_envelope, None)
                                .possible_commit
                            {
                                step_err.effect_started = true;
                            }
                            out.push(Err(app_error(&step_err)));
                        }
                        for _ in (fail_idx + 1)..calls.len() {
                            out.push(Err(not_run_sibling()));
                        }
                        out
                    } else {
                        let mut out = Vec::with_capacity(calls.len());
                        let step0_may_have_landed = if can_pass_through_refusal(
                            "run_steps",
                            &envelope,
                            &run_steps_payload,
                            &top_err,
                        ) {
                            let refused = refused_app_reply(&envelope, &top_err);
                            let landed = refused.effect.may_have_landed();
                            out.push(Ok(refused));
                            landed
                        } else {
                            if driver_outcome_safety(
                                Some("run_steps"),
                                &envelope,
                                Some(&run_steps_payload),
                            )
                            .possible_commit
                            {
                                top_err.effect_started = true;
                            }
                            let step0_err = app_error(&top_err);
                            let landed = step0_err.effect().may_have_landed();
                            out.push(Err(step0_err));
                            landed
                        };
                        for _ in 1..calls.len() {
                            if step0_may_have_landed {
                                out.push(Err(unknown_sibling()));
                            } else {
                                out.push(Err(not_run_sibling()));
                            }
                        }
                        out
                    }
                } else {
                    let mut out = Vec::with_capacity(calls.len());
                    for i in 0..calls.len() {
                        out.push(Ok(ok_step_reply(i)));
                    }
                    out
                }
            }
        };

        let resolve_ms = inner.last_driver_resolve_ms.take();
        drop(_cursor_guard);
        drop(_in_flight);
        drop(inner_guard);

        let action_elapsed_ms = action_started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let duration_ms = match resolve_ms {
            Some(r) => action_elapsed_ms.saturating_sub(r),
            None => action_elapsed_ms,
        };
        for ((ctx, _), result) in calls.iter().zip(outcomes.iter_mut()) {
            let effect = match &*result {
                Ok(reply) => reply.effect,
                Err(error) => error.effect(),
            };
            let is_ok_unknown = matches!(&*result, Ok(reply) if reply.effect == Effect::Unknown);
            let mut terminal = super::audit_log::Record::new(
                ctx,
                AppMethod::PressKey,
                Some(effect),
                result.is_ok(),
                Some(duration_ms),
            );
            if let Some(r) = resolve_ms {
                terminal.set_resolve_ms(Some(r));
            }
            if !is_ok_unknown {
                terminal.set_window(Some(target_window_id));
                terminal.set_bundle(Some(&app_identity));
            }
            match &*result {
                Ok(reply) => {
                    let category = reply.value.get("category").and_then(Value::as_str);
                    let refusal_obj = reply.value.get("refusal").and_then(Value::as_object);
                    if category == Some("refused")
                        && refusal_obj
                            .and_then(|r| r.get("recoverable"))
                            .and_then(Value::as_bool)
                            == Some(true)
                    {
                        let code = refusal_obj
                            .and_then(|r| r.get("code"))
                            .and_then(Value::as_str)
                            .unwrap_or("driver_refused");
                        let raw_code = refusal_obj
                            .and_then(|r| r.get("refusalCode"))
                            .and_then(Value::as_str);
                        terminal.mark_refused_recoverable(code, raw_code);
                    } else {
                        if category == Some("confirmed") && reply.effect == Effect::Started {
                            terminal.mark_completed();
                        }
                        terminal.classify(None);
                    }
                }
                Err(error) => {
                    terminal.classify(Some(error));
                }
            }
            let desk = self.desk.clone();
            let terminal_res = tokio::task::spawn_blocking(move || desk.audit(&terminal))
                .await
                .unwrap_or_else(|_| Err(std::io::Error::other("computer audit task failed")));
            self.publish_activity();
            if let Err(err) = terminal_res {
                tracing::error!(
                    target: "goat2_host::cua",
                    audit_code = self.desk.audit_error_code().map(|c| c.as_str()),
                    io_kind = ?err.kind(),
                    "computer audit outcome write failed in press_key batch"
                );
                if effect.may_have_landed() {
                    *result = Err(AppError::new(
                        "computer_audit_outcome_unknown",
                        "The action may have completed but its audit record failed.",
                        Effect::Unknown,
                    ));
                }
            }
        }
        Some(outcomes)
    }

    async fn emergency_stop_all(&self, reason: &str) -> Vec<ThreadId> {
        CuaAppEngine::emergency_stop_all(self, reason)
            .await
            .halted_threads
    }

    async fn resume_emergency_stop(&self) -> bool {
        self.resume_from_emergency_stop()
    }

    async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
        CuaAppEngine::set_agent_cursor_enabled(self, enabled).await
    }

    fn host_cursor_allowed(&self) -> bool {
        self.cursor_config().show_agent_cursor
    }

    fn effective_cursor_enabled(&self) -> bool {
        self.cursor_config().effective_enabled()
    }

    fn control_state(&self) -> goat2_contracts::ComputerUseControlState {
        CuaAppEngine::control_state(self)
    }

    fn set_control_state_observer(&self, observer: ControlStateObserver) {
        CuaAppEngine::set_control_state_observer(self, observer);
    }

    fn set_cursor_phases(&self, phases: ScreenCursorPhases) {
        CuaAppEngine::set_cursor_phases(self, phases);
    }

    fn attach_cursor_hub(
        self: Arc<Self>,
        hub: &Arc<crate::cursor::CursorHub>,
        phases: ScreenCursorPhases,
    ) {
        CuaAppEngine::attach_cursor_hub(&self, hub, phases);
    }

    fn finish_cursor_run(&self, run_id: &str) {
        CuaAppEngine::finish_cursor_run(self, run_id);
    }

    fn clear_thread_cursors(&self, thread_id: &str) {
        let tid = ThreadId(thread_id.to_owned());
        self.hide_thread_cursors(&tid, CursorHideReason::Ended);
        let (cmd, forgets) = {
            let mut bridge = self
                .overlay_bridge
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let cmd = bridge.unbind_thread(&tid);
            let forgets = bridge.drain_pending_cursor_forgets();
            (cmd, forgets)
        };
        if let Some(cmd) = cmd {
            self.send_active_overlay(cmd);
        }
        self.spawn_daemon_cursor_forgets(forgets);
        self.activity_handle().clear_thread(&tid);
        self.clear_live_targets(&tid);
    }

    async fn on_session_lock(&self, locked: bool, reasons: &[String]) {
        CuaAppEngine::on_session_lock(self, locked, reasons).await;
    }

    async fn on_turn_ended(&self, session_key: &str, turn_rank: u64, reason: TurnEndReason) {
        CuaAppEngine::on_turn_ended(self, session_key, turn_rank, reason).await;
    }

    fn invalidate_readiness(&self) {
        CuaAppEngine::invalidate_readiness(self);
    }

    fn cua_activity_state(&self) -> CuaActivityState {
        CuaAppEngine::cua_activity_state(self)
    }

    fn watch_cua_activity(&self) -> Option<tokio::sync::watch::Receiver<CuaActivityState>> {
        Some(CuaAppEngine::watch_cua_activity(self))
    }

    fn update_escape_tap_available(&self, available: bool) {
        CuaAppEngine::update_escape_tap_available(self, available);
    }

    async fn availability_diagnostic(&self, thread: &ThreadId) -> AppAvailabilityDiagnostic {
        if !self.is_enabled() {
            return AppAvailabilityDiagnostic {
                available: false,
                reason: AppAvailabilityReason::DisabledInSettings,
                code: "computer_use_disabled".to_owned(),
                message: "Computer use is turned off in Settings > Computer use.".to_owned(),
                next_step: Some(
                    "Turn on Computer Use in Settings > Computer use, then try again.".to_owned(),
                ),
            };
        }
        if let Some(stopped) = self.emergency_stop_state() {
            return AppAvailabilityDiagnostic {
                available: false,
                reason: AppAvailabilityReason::EmergencyStopped,
                code: "computer_use_emergency_stopped".to_owned(),
                message: stopped.reason,
                next_step: Some(
                    "Resume computer use explicitly before making a new request.".to_owned(),
                ),
            };
        }
        if self.is_session_locked() {
            return AppAvailabilityDiagnostic::from_readiness(&AppReadiness::NotReady {
                code: "screen_locked",
                next_step: "The screen is locked. Ask the person to unlock the screen, then observe and call again.",
            });
        }
        if self.pause().is_paused() {
            return AppAvailabilityDiagnostic {
                available: false,
                reason: AppAvailabilityReason::PausedByHumanInput,
                code: "screen_paused".to_owned(),
                message: "Paused, you used the screen · Resume".to_owned(),
                next_step: Some(
                    "Resume computer use after finishing your screen interaction.".to_owned(),
                ),
            };
        }
        if self.is_stop_fenced() {
            return AppAvailabilityDiagnostic {
                available: false,
                reason: AppAvailabilityReason::DriverStopUnconfirmed,
                code: "driver_stop_unconfirmed".to_owned(),
                message: "The previous computer use driver stop was not confirmed; follow-up actions are fenced until recovery.".to_owned(),
                next_step: Some(
                    "Observe the desktop or check readiness to confirm recovery before acting again.".to_owned(),
                ),
            };
        }
        AppAvailabilityDiagnostic::from_readiness(&self.readiness(thread).await)
    }
}

#[allow(dead_code)]
fn _assert_send() {
    fn is_send<T: Send + Sync>() {}
    is_send::<CuaAppEngine>();
    let _ = HashSet::<u8>::new();
    let _ = app_key("x");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::app_port::{AppBinding, AppLimits};
    include!("browser_surface_tests.rs");

    static SECURE_SAMPLES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// Secure input on for exactly one sample, the third: neither the first nor a check at the end.
    fn secure_once() -> bool {
        SECURE_SAMPLES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2
    }

    #[test]
    fn a_moment_of_secure_input_during_the_capture_drops_the_frame() {
        let watch = SecureWatch::start(secure_once);
        // Bounded wait until the watcher has taken its samples past the secure one.
        let started = std::time::Instant::now();
        while SECURE_SAMPLES.load(std::sync::atomic::Ordering::SeqCst) < 4 {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the watcher never sampled"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(watch.finish(|| false));
        assert!(!SecureWatch::start(|| false).finish(|| false));
    }

    #[test]
    fn focus_lands_on_either_flag() {
        assert!(focus_landed(
            &json!({"focused": false, "focus_confirmed": true})
        ));
        assert!(focus_landed(&json!({"focused": true})));
        assert!(focus_landed(&json!({"focus_confirmed": true})));
        assert!(!focus_landed(
            &json!({"focused": false, "focus_confirmed": false})
        ));
        assert!(!focus_landed(&json!({})));
    }

    #[test]
    fn launch_forwards_only_the_approved_bundle() {
        let args = json!({
            "bundle_id": "com.apple.TextEdit",
            "path": "/Applications/Other.app",
            "prefer_path": "/Applications/Other.app",
            "launch_path": "/Applications/Other.app",
            "name": "Other",
            "bind": true,
        });
        assert_eq!(
            launch_args("com.apple.TextEdit", &args),
            json!({"bundle_id": "com.apple.TextEdit", "bind": true})
        );
        let plan = crate::cua::desktop::launch::launch_plan(
            "darwin",
            &crate::cua::desktop::launch::LaunchQuery {
                bundle_id: Some("com.apple.TextEdit".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(plan.args, json!({"bundle_id": "com.apple.TextEdit"}));
        assert_eq!(plan.fallback, None);
        assert_eq!(
            launch_args("com.apple.TextEdit", &json!({}))["bind"],
            json!(false)
        );
    }

    #[derive(Default)]
    struct Desk {
        asked: std::sync::Mutex<Vec<String>>,
        answer: std::sync::Mutex<Option<AppAnswer>>,
        resume_asked: std::sync::Mutex<Vec<i64>>,
        resumed: std::sync::atomic::AtomicBool,
        /// Threads whose run has ended (Stop).
        stopped: std::sync::Mutex<HashSet<String>>,
        /// The one thread whose Resume request a person approved.
        resumed_on: std::sync::Mutex<Option<String>>,
        /// G36: allow-computer-use requests opened (missing grants each time), declines, closes.
        asked_permissions: std::sync::Mutex<Vec<Vec<&'static str>>>,
        declined: std::sync::atomic::AtomicBool,
        closed_permissions: std::sync::atomic::AtomicUsize,
        /// An earlier run's Always allow, as the log would show it.
        always: std::sync::atomic::AtomicBool,
        /// The run was not started by a person (a bot, schedule or agent started it).
        not_person: std::sync::atomic::AtomicBool,
        /// Whether the thread is configured in `RuntimeMode::FullAccess`.
        full_access: std::sync::atomic::AtomicBool,
        /// Revokes waiting for the engine.
        revoked: std::sync::Mutex<Vec<(ThreadId, String)>>,
        audit_records: std::sync::Mutex<Vec<serde_json::Value>>,
        audit_calls: std::sync::atomic::AtomicUsize,
        audit_fail_on: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl ApprovalDesk for Desk {
        fn audit(&self, record: &crate::cua::audit_log::Record) -> std::io::Result<()> {
            let call = self
                .audit_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            if self.audit_fail_on.load(std::sync::atomic::Ordering::SeqCst) == call {
                return Err(std::io::Error::other("injected audit failure"));
            }
            self.audit_records
                .lock()
                .unwrap()
                .push(serde_json::to_value(record).unwrap());
            Ok(())
        }

        async fn full_access(&self, _: &ThreadId) -> bool {
            self.full_access.load(std::sync::atomic::Ordering::SeqCst)
        }
        async fn ask(&self, _: &ThreadId, _: &RunId, app: &str) -> Result<(), ()> {
            self.asked.lock().unwrap().push(app.to_owned());
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            *self.answer.lock().unwrap()
        }
        async fn ask_resume(&self, _: &ThreadId, _: &RunId, paused_at: i64) -> Result<(), ()> {
            self.resume_asked.lock().unwrap().push(paused_at);
            Ok(())
        }
        async fn resumed(&self, thread: &ThreadId, _: &RunId, _: i64) -> bool {
            self.resumed.load(std::sync::atomic::Ordering::SeqCst)
                || self.resumed_on.lock().unwrap().as_deref() == Some(thread.as_str())
        }
        async fn run_active(&self, thread: &ThreadId) -> bool {
            !self.stopped.lock().unwrap().contains(thread.as_str())
        }
        async fn always_allowed(&self, _: &ThreadId, _: &str) -> bool {
            self.always.load(std::sync::atomic::Ordering::SeqCst)
        }
        async fn person_started(&self, _: &ThreadId, _: &RunId) -> bool {
            !self.not_person.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn take_revocations(&self) -> Vec<(ThreadId, String)> {
            std::mem::take(&mut *self.revoked.lock().unwrap())
        }
        async fn ask_permissions(
            &self,
            _: &ThreadId,
            _: &RunId,
            grantee: &str,
            missing: &[&'static str],
        ) -> Result<(), ()> {
            assert_eq!(grantee, "GOAT 2 Computer Use (Dev)");
            self.asked_permissions
                .lock()
                .unwrap()
                .push(missing.to_vec());
            Ok(())
        }
        async fn permissions_declined(&self, _: &ThreadId, _: &RunId) -> bool {
            self.declined.load(std::sync::atomic::Ordering::SeqCst)
        }
        async fn close_permissions(&self, _: &ThreadId, _: &RunId) {
            self.closed_permissions
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// A fake helper speaking the helper's stdio protocol (hello, then one permissions answer):
    /// its grants are on once `flag` exists. Each read is a fresh process, as with the real one.
    #[cfg(unix)]
    fn fake_helper(
        dir: &std::path::Path,
        flag: &std::path::Path,
    ) -> super::super::driver::HelperApp {
        const SCRIPT: &str = r#"#!/bin/sh
echo '{"type":"hello","protocol":1,"pid":4242,"bundleId":"si.goat.goat2.dev.computer-use","features":["watch","sessions","overlayAck"]}'
read line
if [ -f "$FLAG" ]; then g=true; else g=false; fi
echo '{"id":"grants","result":{"accessibility":'$g',"screenRecording":'$g'}}'
read line
"#;
        let script = SCRIPT.replace("$FLAG", &flag.display().to_string());
        let exe = write_fake_mcp_executable(dir, "fake-helper", &script);
        super::super::driver::HelperApp {
            app: dir.join("Fake.app"),
            executable: exe,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: super::super::helper::HelperSource::Bundled,
        }
    }

    #[tokio::test]
    async fn disabled_toggle_fails_closed_on_readiness_and_calls() {
        let desk = Arc::new(Desk::default());
        let engine = Arc::new(CuaAppEngine::new(None, None, desk));
        let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
        engine.attach_settings(rx);
        assert!(engine.is_enabled());

        // Turn off computerUseEnabled: both readiness and call must fail closed immediately.
        tx.send_modify(|s| s.computer_use_enabled = false);
        assert!(!engine.is_enabled());
        let c = ctx(None, None);
        assert_eq!(
            engine.readiness(&c.thread).await,
            AppReadiness::NotReady {
                code: "computer_use_disabled",
                next_step: "Computer use is turned off in Settings > Permissions. Turn it on to let agents use desktop apps.",
            }
        );
        let err = engine
            .call(c, AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "computer_use_disabled");
        assert_eq!(err.effect(), Effect::NotSent);
    }

    #[cfg(unix)]
    async fn audit_engine_with_fake_driver(desk: Arc<Desk>) -> (CuaAppEngine, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("audit-test-driver.jsonl");
        let extra = r#"
        if name == "get_window_state":
            content = [{"type": "text", "text": "window"}]
            if args.get("include_screenshot"):
                content.append({"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="})
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": content,
                "structuredContent": {
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "window_bounds": {"x": 0, "y": 0, "w": 400, "h": 300},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True,
                    "snapshot_id": "snap-1",
                    "elements": [
                        {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 0, "y": 0, "w": 400, "h": 300}}
                    ]
                },
                "isError": False
            }})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "audit-test-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app starts the fake driver");
        desk.audit_records.lock().unwrap().clear();
        desk.audit_calls
            .store(0, std::sync::atomic::Ordering::SeqCst);
        (engine, dir)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn audit_success_and_refusal_preserve_privacy_and_current_gates() {
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let (engine, _dir) = audit_engine_with_fake_driver(desk.clone()).await;
        engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observation succeeds through the unchanged inner path");
        let _ = engine.emergency_stop_esc().await;
        let error = engine
            .call(
                bound_ctx(),
                AppMethod::TypeText,
                json!({"text":"SECRET-CANARY-TYPED"}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code(), "computer_use_emergency_stopped");
        let records = desk.audit_records.lock().unwrap();
        assert_eq!(records.len(), 4);
        let text = serde_json::to_string(&*records).unwrap();
        assert!(!text.contains("SECRET-CANARY-TYPED"));
        assert!(records[0]["window"].is_null());
        assert!(records[0]["bundle"].is_null());
        assert_eq!(records[1]["outcome"], "completed");
        assert_eq!(records[1]["window"], 7);
        assert_eq!(records[1]["bundle"], "com.apple.TextEdit");
        assert!(records[2]["window"].is_null());
        assert!(records[2]["bundle"].is_null());
        assert_eq!(records[3]["refusal"], "computer_use_emergency_stopped");
        assert_eq!(records[3]["window"], 7);
        assert_eq!(records[3]["bundle"], "com.apple.TextEdit");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn audit_attributes_recoverable_refusals_confirmed_writes_and_unknown_privacy() {
        let dir = tempfile::Builder::new()
            .prefix("cua-audit-df805-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{"x":0,"y":0,"width":400,"height":300},
                "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXButton \"Save\"\n  - [2] AXButton \"Blocked\"\n  - [3] AXButton \"Unknown\"",
                "elements_complete":True,"snapshot_id":"snap-audit",
                "elements":[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":400,"h":300}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":"Save","actions":["AXPress"],"frame":{"x":10,"y":10,"w":50,"h":20}},
                    {"element_index":2,"element_token":"t2","parent_index":0,"role":"AXButton","label":"Blocked","actions":["AXPress"],"frame":{"x":70,"y":10,"w":50,"h":20}},
                    {"element_index":3,"element_token":"t3","parent_index":0,"role":"AXButton","label":"Unknown","actions":["AXPress"],"frame":{"x":130,"y":10,"w":50,"h":20}}
                ]
            })})
            handled = True
        elif name == "click":
            tok = args.get("element_token")
            if tok == "t1":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed"})})
                handled = True
            elif tok == "t2":
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"target_obstructed"
                },"button covered")})
                handled = True
            elif tok == "t3":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"unverifiable"})})
                handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "audit-df805-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");
        // Cold bind_app must record separated resolve_ms on its terminal audit record.
        {
            let recs = desk.audit_records.lock().unwrap();
            assert!(
                recs.last().unwrap().get("resolve_ms").is_some(),
                "cold resolve must separate resolve_ms: {:?}",
                recs.last()
            );
            assert_eq!(recs.last().unwrap()["bundle"], "com.apple.TextEdit");
            assert_eq!(recs.last().unwrap()["window"], 7);
        }
        let obs = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        let elements = obs.value["elements"].as_array().unwrap();
        let ref_of = |idx: u64| elements.iter().find(|e| e["index"] == idx).unwrap()["ref"].clone();
        desk.audit_records.lock().unwrap().clear();

        // 1. Confirmed write -> outcome == "completed" with bundle & window.
        let ok = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": ref_of(1)}),
            )
            .await
            .expect("confirmed click");
        assert_eq!(ok.value["category"], "confirmed");

        // 2. Tier 2 pass-through refusal -> outcome == "refused_recoverable", raw_code, bundle & window.
        let pass = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": ref_of(2)}),
            )
            .await
            .expect("recoverable refusal");
        assert_eq!(pass.value["category"], "refused");
        assert_eq!(pass.value["refusal"]["recoverable"], true);

        // 3. Ok(Effect::Unknown) -> outcome == "unknown", window: null, bundle: null (privacy).
        let unk = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": ref_of(3)}),
            )
            .await
            .expect("unverifiable click");
        assert_eq!(unk.effect, Effect::Unknown);

        let recs = desk.audit_records.lock().unwrap();
        assert_eq!(recs.len(), 6);
        assert_eq!(recs[1]["outcome"], "completed");
        assert_eq!(recs[1]["bundle"], "com.apple.TextEdit");
        assert_eq!(recs[1]["window"], 7);

        assert_eq!(recs[3]["outcome"], "refused_recoverable");
        assert_eq!(recs[3]["refusal"], "driver_refused");
        assert_eq!(recs[3]["raw_code"], "target_obstructed");
        assert_eq!(recs[3]["bundle"], "com.apple.TextEdit");
        assert_eq!(recs[3]["window"], 7);

        assert_eq!(recs[5]["outcome"], "unknown");
        assert!(recs[5]["window"].is_null());
        assert!(recs[5]["bundle"].is_null());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn audit_failures_fail_closed_without_hiding_the_original_read_refusal() {
        let desk = Arc::new(Desk::default());
        desk.audit_fail_on
            .store(1, std::sync::atomic::Ordering::SeqCst);
        let engine = CuaAppEngine::new(None, None, desk.clone());
        let error = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x":1,"y":2}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "computer_audit_unavailable");
        assert!(error.nothing_sent());
        let read = engine
            .call(bound_ctx(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(read.code(), "computer_use_driver_missing");

        // EndForeground returns control to the person and must not be held by an audit outage.
        let next = desk.audit_calls.load(std::sync::atomic::Ordering::SeqCst) + 1;
        desk.audit_fail_on
            .store(next, std::sync::atomic::Ordering::SeqCst);
        let ended = engine
            .call(bound_ctx(), AppMethod::EndForeground, json!({}))
            .await
            .expect("EndForeground still releases control when the attempt write failed");
        assert_eq!(ended.value["ended"], true);

        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let (engine, _dir) = audit_engine_with_fake_driver(desk.clone()).await;
        let shot = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("fake screenshot precedes the input on every OS");
        let element_ref = shot.value["elements"][0]["ref"].clone();
        let fail_at = desk.audit_calls.load(std::sync::atomic::Ordering::SeqCst) + 2;
        desk.audit_fail_on
            .store(fail_at, std::sync::atomic::Ordering::SeqCst);
        let error = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": element_ref}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code(), "computer_audit_outcome_unknown");
        assert_eq!(desk.audit_records.lock().unwrap().len(), 3);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn disabling_toggle_mid_grant_wait_aborts_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join("never-created");
        let desk = Arc::new(Desk::default());
        let engine = Arc::new(helper_engine(
            desk.clone(),
            fake_helper(dir.path(), &flag),
            dir.path(),
        ));
        let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
        engine.attach_settings(rx);
        let mut c = ctx(None, None);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let waiting = engine.wait_for_grants(&c);
        let disable = async {
            let started = std::time::Instant::now();
            while desk.asked_permissions.lock().unwrap().is_empty() {
                assert!(started.elapsed() < Duration::from_secs(10));
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tx.send_modify(|s| s.computer_use_enabled = false);
        };
        let (outcome, ()) = tokio::join!(waiting, disable);
        let err = outcome.unwrap_err();
        assert_eq!(err.code(), "computer_use_disabled");
        assert_eq!(err.effect(), Effect::NotSent);
    }

    #[cfg(unix)]
    fn helper_engine(
        desk: Arc<Desk>,
        helper: super::super::driver::HelperApp,
        dir: &std::path::Path,
    ) -> CuaAppEngine {
        let engine = CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.join("cua"))),
            None,
            desk,
        );
        engine
            .grants_missing
            .store(true, std::sync::atomic::Ordering::SeqCst);
        engine
    }

    /// G36: a call waits for the helper's grants: it opens the request once, and goes on as soon
    /// as the grants are there (the request closed, the driver marked for restart).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_call_waits_for_the_helpers_grants_and_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join("granted");
        let desk = Arc::new(Desk::default());
        let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
        let mut c = ctx(None, None);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let waiting = engine.wait_for_grants(&c);
        let grant = async {
            // Bounded: the request is opened (proof the wait started) before the grant appears.
            let started = std::time::Instant::now();
            while desk.asked_permissions.lock().unwrap().is_empty() {
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "no request opened"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            std::fs::write(&flag, "").unwrap();
        };
        let (waited, ()) = tokio::join!(waiting, grant);
        waited.expect("goes on once granted");
        assert_eq!(
            *desk.asked_permissions.lock().unwrap(),
            vec![vec!["accessibility", "screen_recording"]]
        );
        assert_eq!(
            desk.closed_permissions
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        assert!(
            !engine
                .grants_missing
                .load(std::sync::atomic::Ordering::SeqCst)
        );
        assert!(
            engine
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
        );
    }

    /// G36 (review P2-2): a run whose person declined stays refused even after the grants
    /// arrive (through another run), nothing sent; another run goes on.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_declined_run_stays_refused_after_the_grants_arrive() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join("granted");
        let desk = Arc::new(Desk::default());
        desk.declined
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
        let mut c = ctx(None, None);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        let error = engine.wait_for_grants(&c).await.unwrap_err();
        assert_eq!(error.code(), "computer_use_permission_declined");
        // The grants arrive through another run.
        std::fs::write(&flag, "").unwrap();
        desk.declined
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let mut other = ctx(None, None);
        other.run_id = RunId::new("run-2");
        other.deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        engine
            .wait_for_grants(&other)
            .await
            .expect("another run goes on");
        assert!(
            !engine
                .grants_missing
                .load(std::sync::atomic::Ordering::SeqCst)
        );
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        let error = engine
            .call(c, AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "computer_use_permission_declined");
        assert!(error.nothing_sent());
    }

    #[cfg(unix)]
    #[derive(Default)]
    struct Guide {
        shown: std::sync::Mutex<Vec<&'static str>>,
        closed: std::sync::atomic::AtomicUsize,
    }

    #[cfg(unix)]
    #[async_trait]
    impl PermissionGuide for Guide {
        async fn show(
            &self,
            _: &ThreadId,
            permission: &'static str,
            app: &std::path::Path,
            name: &'static str,
            _: tokio::time::Instant,
        ) -> Option<String> {
            assert!(app.ends_with("Fake.app"));
            assert_eq!(name, "GOAT 2 Computer Use (Dev)");
            let mut shown = self.shown.lock().unwrap();
            shown.push(permission);
            Some(format!("guide-{}", shown.len()))
        }
        async fn close(&self, id: &str) {
            assert!(id.starts_with("guide-"));
            self.closed
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// G36 H3 part 2: the guide shows the missing permission while the call waits and closes
    /// when the grants arrive.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_guide_shows_while_the_call_waits_and_closes_on_the_grant() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join("granted");
        let desk = Arc::new(Desk::default());
        let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
        let guide = Arc::new(Guide::default());
        engine.set_guide(guide.clone());
        let mut c = ctx(None, None);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let grant = async {
            // Bounded: the guide is shown (proof the wait started) before the grant appears.
            let started = std::time::Instant::now();
            while guide.shown.lock().unwrap().is_empty() {
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "no guide shown"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            std::fs::write(&flag, "").unwrap();
        };
        let (waited, ()) = tokio::join!(engine.wait_for_grants(&c), grant);
        waited.expect("goes on once granted");
        assert_eq!(*guide.shown.lock().unwrap(), vec!["accessibility"]);
        // Closed on its own task: bounded wait for it.
        let started = std::time::Instant::now();
        while guide.closed.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the guide was not closed"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(guide.closed.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// H3b review P2-2: a call dropped while it waits (Stop, the cell's deadline) still closes
    /// the guide it showed.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_dropped_wait_closes_its_guide() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join("never");
        let desk = Arc::new(Desk::default());
        let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
        let guide = Arc::new(Guide::default());
        engine.set_guide(guide.clone());
        let mut c = ctx(None, None);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(40);
        {
            let waiting = engine.wait_for_grants(&c);
            tokio::pin!(waiting);
            // Bounded: run the wait until it has shown the guide, then drop it.
            let started = std::time::Instant::now();
            loop {
                tokio::select! {
                    _ = &mut waiting => panic!("the wait ended on its own"),
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {}
                }
                if !guide.shown.lock().unwrap().is_empty() {
                    break;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "no guide shown"
                );
            }
        }
        let started = std::time::Instant::now();
        while guide.closed.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the guide was not closed"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// G36: without the grants by the cell's deadline the call is refused pending, nothing sent;
    /// a decline refuses declined.
    #[cfg(unix)]
    #[tokio::test]
    async fn without_the_grants_a_call_is_refused_pending_or_declined() {
        let dir = tempfile::tempdir().unwrap();
        let flag = dir.path().join("never");
        let desk = Arc::new(Desk::default());
        let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
        let mut c = ctx(None, None);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        let error = engine.wait_for_grants(&c).await.unwrap_err();
        assert_eq!(error.code(), "computer_use_permission_pending");
        assert!(error.nothing_sent());
        assert_eq!(
            desk.closed_permissions
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        desk.declined
            .store(true, std::sync::atomic::Ordering::SeqCst);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        let error = engine.wait_for_grants(&c).await.unwrap_err();
        assert_eq!(error.code(), "computer_use_permission_declined");
        assert!(error.nothing_sent());
    }

    /// Stop: another thread's lease holds the app (app_busy, nothing sent) while its run is
    /// active; once that run has ended the lease is released and the call is admitted.
    #[tokio::test]
    async fn a_stopped_threads_lease_no_longer_holds_the_app() {
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(None, None, desk.clone());
        let need = AppNeed::App {
            pid: 42,
            window_id: 7,
            app: Some("com.apple.TextEdit".into()),
        };
        let now = now_ms();
        let mut inner = engine.inner.lock().await;
        inner
            .leases
            .record_use(&ThreadId::new("thread-b"), &need, now);
        let error = engine
            .gate(&mut inner, &ctx(None, None), &need, now)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "app_busy");
        assert!(error.nothing_sent());
        desk.stopped.lock().unwrap().insert("thread-b".into());
        engine
            .gate(&mut inner, &ctx(None, None), &need, now)
            .await
            .unwrap();
        assert!(
            inner
                .leases
                .holders(&ThreadId::new("thread-a"), now)
                .is_empty()
        );
    }

    /// A person's input pauses every app input (screen_paused, nothing sent) and opens one
    /// Resume request for the thread's run; the person's Resume there lifts the pause.
    #[tokio::test]
    async fn a_persons_input_pauses_until_they_resume() {
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(None, None, desk.clone());
        let need = AppNeed::App {
            pid: 42,
            window_id: 7,
            app: Some("com.apple.TextEdit".into()),
        };
        let now = now_ms();
        {
            let mut inner = engine.inner.lock().await;
            engine
                .gate(&mut inner, &ctx(None, None), &need, now)
                .await
                .unwrap();
        }
        // Inside the judging window: an event no agent call covers is a person's.
        let judged = engine.pause().human_input(
            now_ms(),
            &[(now_ms(), Some(super::super::input_log::InputKind::Pointer))],
        );
        assert_eq!(judged, super::super::leases::HumanInput::Paused);
        let paused_at = engine.pause().paused_at().expect("paused");
        for _ in 0..2 {
            let mut inner = engine.inner.lock().await;
            let error = engine
                .gate(&mut inner, &ctx(None, None), &need, now_ms())
                .await
                .unwrap_err();
            assert_eq!(error.code(), "screen_paused");
            assert!(error.nothing_sent());
        }
        assert_eq!(
            *desk.resume_asked.lock().unwrap(),
            vec![paused_at, paused_at]
        );
        desk.resumed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut inner = engine.inner.lock().await;
        engine
            .gate(&mut inner, &ctx(None, None), &need, now_ms())
            .await
            .unwrap();
        assert!(!engine.pause().is_paused());
    }

    /// A Resume approved on one conversation's request lifts the pause for another's call.
    #[tokio::test]
    async fn a_resume_on_any_conversation_lifts_the_pause_for_all() {
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(None, None, desk.clone());
        let now = now_ms();
        {
            let mut inner = engine.inner.lock().await;
            engine
                .gate(&mut inner, &ctx(None, None), &AppNeed::None, now)
                .await
                .unwrap();
        }
        engine.pause().human_input(
            now_ms(),
            &[(now_ms(), Some(super::super::input_log::InputKind::Keyboard))],
        );
        assert!(engine.pause().is_paused());
        let mut other = ctx(None, None);
        other.thread = ThreadId::new("thread-b");
        other.run_id = RunId::new("run-b");
        let mut inner = engine.inner.lock().await;
        let error = engine
            .gate(&mut inner, &ctx(None, None), &AppNeed::None, now_ms())
            .await
            .unwrap_err();
        assert_eq!(error.code(), "screen_paused");
        *desk.resumed_on.lock().unwrap() = Some("thread-a".into());
        engine
            .gate(&mut inner, &other, &AppNeed::None, now_ms())
            .await
            .unwrap();
        assert!(!engine.pause().is_paused());
    }

    /// The gate opens the lease idle window after an admitted input, but no human-input monitor
    /// starts: a person's ordinary pointer or keyboard use never pauses computer use (GOAT 1
    /// parity, owner 2026-12-03), so moving the mouse elsewhere leaves a background app call alone.
    #[tokio::test]
    async fn the_judging_window_opens_with_an_admitted_input() {
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        assert_eq!(
            engine
                .active_until
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        assert!(engine.inner.lock().await.monitor.is_none());
        let now = now_ms();
        let mut inner = engine.inner.lock().await;
        engine
            .gate(&mut inner, &ctx(None, None), &AppNeed::None, now)
            .await
            .unwrap();
        assert_eq!(
            engine
                .active_until
                .load(std::sync::atomic::Ordering::SeqCst),
            now + APP_LEASE_IDLE_MS
        );
        assert!(inner.monitor.is_none());
    }

    /// A pause that holds refuses every app call at once, reads included: list_windows and
    /// list_apps answer screen_paused, nothing sent, without reaching a driver, and the run is
    /// asked for Resume (owner 2026-12-03: a paused listWindows waited 15 s for its deadline).
    #[tokio::test]
    async fn a_paused_read_is_refused_at_once_without_the_driver() {
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(None, None, desk.clone());
        let now = now_ms();
        engine.pause().human_input(now, &[(now, None)]);
        let paused_at = engine.pause().paused_at().expect("paused");
        let started = std::time::Instant::now();
        for method in [AppMethod::ListWindows, AppMethod::ListApps] {
            let err = engine
                .call(ctx(None, None), method, json!({}))
                .await
                .expect_err("a paused read is refused");
            assert_eq!(err.code(), "screen_paused");
            assert!(err.nothing_sent());
        }
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(
            *desk.resume_asked.lock().unwrap(),
            vec![paused_at, paused_at]
        );
    }

    fn ctx(binding: Option<AppBinding>, target: Option<Value>) -> AppCallCtx {
        AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: ThreadId::new("thread-a"),
            run_id: RunId::new("run-1"),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id: 1,
            binding,
            target_ref: target,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        }
    }

    fn bound_ctx() -> AppCallCtx {
        ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 7,
            }),
            Some(
                json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
            ),
        )
    }

    #[cfg(unix)]
    fn startup_ctx() -> AppCallCtx {
        startup_ctx_from(ctx(None, None))
    }

    #[cfg(unix)]
    fn startup_ctx_from(mut context: AppCallCtx) -> AppCallCtx {
        context.deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        context
    }

    #[cfg(unix)]
    async fn wait_fake_driver_startup<T>(
        log: &std::path::Path,
        call: impl std::future::Future<Output = T>,
    ) -> T {
        let ready = log.with_extension("initialize-ready");
        // Each wrapped call must prove the generation it starts, not reuse an earlier child's marker.
        let _ = std::fs::remove_file(&ready);
        let wait = async {
            tokio::time::timeout(Duration::from_secs(30), async {
                while !ready.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("fake driver did not answer initialize");
        };
        let (result, ()) = tokio::join!(call, wait);
        result
    }

    async fn engine_with_binding(desk: Arc<Desk>) -> CuaAppEngine {
        let engine = CuaAppEngine::new(None, None, desk);
        engine.inner.lock().await.bindings.insert(
            (ThreadId::new("thread-a"), 42, 7),
            (
                "com.apple.TextEdit".into(),
                Some("com.apple.TextEdit".into()),
            ),
        );
        engine
    }

    #[tokio::test]
    async fn without_a_driver_nothing_is_sent_and_readiness_says_so() {
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        let ready = engine.readiness(&ThreadId::new("t")).await;
        assert_eq!(
            ready,
            AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                next_step: "Install a GOAT 2 build that includes computer use."
            }
        );
        let error = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "computer_use_driver_missing");
        assert!(error.nothing_sent());
    }

    #[tokio::test]
    async fn methods_this_build_does_not_send_are_refused_as_not_sent() {
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        // Hover is now routed through the bound-window input pipeline (stale_reference when unbound).
        let hover_err = engine
            .call(bound_ctx(), AppMethod::Hover, json!({"x": 10, "y": 20}))
            .await
            .unwrap_err();
        assert_eq!(hover_err.code(), "stale_reference");
        assert!(hover_err.nothing_sent());

        // ListMenuBarExtras is now routed read-only: rejects mutating keys before driver lookup,
        // and reports driver_missing when no driver is configured.
        let mutating_err = engine
            .call(
                bound_ctx(),
                AppMethod::ListMenuBarExtras,
                json!({"operation": "click", "item": "Wi-Fi"}),
            )
            .await
            .unwrap_err();
        assert_eq!(mutating_err.code(), "invalid_argument");
        assert!(mutating_err.nothing_sent());

        let missing_driver = engine
            .call(bound_ctx(), AppMethod::ListMenuBarExtras, json!({}))
            .await
            .unwrap_err();
        assert_eq!(missing_driver.code(), "computer_use_driver_missing");
        assert!(missing_driver.nothing_sent());

        let ended = engine
            .call(bound_ctx(), AppMethod::EndForeground, json!({}))
            .await
            .unwrap();
        assert_eq!(ended.effect, Effect::NotSent);
    }

    #[test]
    fn structured_refusal_codes_map_to_actionable_static_app_errors() {
        for (code, expected_substr) in [
            ("save_panel_restricted", "Open/Save"),
            ("security_prompt", "security or permission prompt"),
            ("pointer_busy", "pointer is currently busy"),
            ("private_mode", "private mode"),
        ] {
            let err = app_error(&fail(code, "raw detail"));
            assert_eq!(err.code(), code);
            assert!(err.nothing_sent());
            assert!(
                err.next_step().unwrap().contains(expected_substr),
                "{code}: {:?}",
                err.next_step()
            );
        }
    }

    #[tokio::test]
    async fn a_target_the_engine_never_bound_is_stale() {
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        for method in [
            AppMethod::GetWindowState,
            AppMethod::Click,
            AppMethod::SelectText,
            AppMethod::VerifyState,
            AppMethod::WaitFor,
        ] {
            let error = engine
                .call(bound_ctx(), method, json!({"x": 1, "y": 1}))
                .await
                .unwrap_err();
            assert_eq!(error.code(), "stale_reference", "{method:?}");
            assert!(error.nothing_sent());
        }
    }

    #[tokio::test]
    async fn an_unanswered_app_opens_one_request_and_sends_nothing() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        for method in [AppMethod::Click, AppMethod::GetWindowState] {
            let error = engine
                .call(bound_ctx(), method, json!({"x": 1, "y": 1}))
                .await
                .unwrap_err();
            assert_eq!(error.code(), "app_needs_approval", "{method:?}");
            assert!(error.nothing_sent());
        }
        assert_eq!(
            *desk.asked.lock().unwrap(),
            vec![
                "com.apple.TextEdit".to_owned(),
                "com.apple.TextEdit".to_owned()
            ]
        );
    }

    #[tokio::test]
    async fn the_persons_answer_decides_the_next_call() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
        let denied = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(denied.code(), "app_denied");
        assert!(denied.nothing_sent());

        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        // Allowed: the call reaches the driver, which this test has none of.
        let next = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(next.code(), "computer_use_driver_missing");
        assert!(desk.asked.lock().unwrap().is_empty());
    }

    /// Always allow lasts across runs (and host restarts, through the log): a later run is
    /// admitted without a new request; this run's Deny still outranks it.
    #[tokio::test]
    async fn an_earlier_runs_always_allow_admits_the_app_without_asking() {
        let desk = Arc::new(Desk::default());
        desk.always.store(true, std::sync::atomic::Ordering::SeqCst);
        let engine = engine_with_binding(desk.clone()).await;
        let next = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(
            next.code(),
            "computer_use_driver_missing",
            "admitted, then no driver"
        );
        assert!(desk.asked.lock().unwrap().is_empty());

        let desk = Arc::new(Desk::default());
        desk.always.store(true, std::sync::atomic::Ordering::SeqCst);
        let engine = engine_with_binding(desk.clone()).await;
        engine
            .inner
            .lock()
            .await
            .approvals
            .answer(
                &bound_ctx().thread,
                &bound_ctx().run_id,
                "com.apple.TextEdit",
                AppAnswer::Deny,
            )
            .unwrap();
        let denied = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(denied.code(), "app_denied");
    }

    /// Owner 2026-12-01: a run no person started (bot, schedule, agent) never inherits Always
    /// allow; the person is asked for that run.
    #[tokio::test]
    async fn a_run_no_person_started_asks_despite_always_allow() {
        let desk = Arc::new(Desk::default());
        desk.always.store(true, std::sync::atomic::Ordering::SeqCst);
        desk.not_person
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let engine = engine_with_binding(desk.clone()).await;
        // The in-memory Always allow of an earlier person-started run does not carry either.
        engine
            .inner
            .lock()
            .await
            .approvals
            .answer(
                &bound_ctx().thread,
                &RunId::new("earlier"),
                "com.apple.TextEdit",
                AppAnswer::AlwaysAllow,
            )
            .unwrap();
        let asked = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(asked.code(), "app_needs_approval");
        assert!(asked.nothing_sent());
        assert_eq!(*desk.asked.lock().unwrap(), vec!["com.apple.TextEdit"]);
    }

    /// A person's revoke reaches the running engine before its next call: the app (with this
    /// run's Allow once of it) is asked for again.
    #[tokio::test]
    async fn a_revoke_drops_the_app_before_the_next_call() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        engine
            .inner
            .lock()
            .await
            .approvals
            .answer(
                &bound_ctx().thread,
                &bound_ctx().run_id,
                "com.apple.TextEdit",
                AppAnswer::AlwaysAllow,
            )
            .unwrap();
        desk.revoked
            .lock()
            .unwrap()
            .push((bound_ctx().thread, "COM.APPLE.TEXTEDIT".into()));
        let asked = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(asked.code(), "app_needs_approval");
        assert!(asked.nothing_sent());
    }

    /// A revoke also releases any live app lease the revoked thread held so another thread is not
    /// blocked by `app_busy`.
    #[tokio::test]
    async fn a_revoke_releases_the_threads_app_lease() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        let t1 = bound_ctx().thread;
        let t2 = ThreadId::new("other");
        let now = now_ms();
        {
            let mut inner = engine.inner.lock().await;
            inner.leases.record_use(
                &t1,
                &AppNeed::App {
                    pid: 42,
                    window_id: 1,
                    app: Some("com.apple.TextEdit".into()),
                },
                now,
            );
            assert!(
                !inner.leases.app_holders(&t2, now).is_empty(),
                "t1 holds the lease before revoke"
            );
        }
        desk.revoked
            .lock()
            .unwrap()
            .push((t1, "COM.APPLE.TEXTEDIT".into()));
        let _ = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await;
        let inner = engine.inner.lock().await;
        assert!(
            inner.leases.app_holders(&t2, now).is_empty(),
            "revoke must release t1's lease on the revoked app"
        );
    }

    #[tokio::test]
    async fn a_binding_of_another_window_is_stale() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk).await;
        let other = ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 8,
            }),
            bound_ctx().target_ref,
        );
        let error = engine
            .call(other, AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "stale_reference");
    }

    #[test]
    fn a_possibly_started_error_is_never_reported_as_not_sent() {
        let mut started = fail("downstream_failure", "x");
        started.effect_started = true;
        assert_eq!(app_error(&started).effect(), Effect::Unknown);
        assert!(!app_error(&started).nothing_sent());
        assert!(app_error(&fail("invalid_argument", "x")).nothing_sent());
    }

    #[tokio::test]
    async fn emergency_stop_halts_multiple_sessions_and_requires_explicit_human_resume() {
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(None, None, desk);
        let t1 = ThreadId::new("thread-a");
        let t2 = ThreadId::new("thread-b");
        let now = now_ms();
        {
            let mut inner = engine.inner.lock().await;
            inner.leases.record_use(
                &t1,
                &AppNeed::App {
                    pid: 101,
                    window_id: 1,
                    app: Some("com.apple.TextEdit".into()),
                },
                now,
            );
            inner.leases.record_use(
                &t2,
                &AppNeed::App {
                    pid: 202,
                    window_id: 2,
                    app: Some("com.apple.Notes".into()),
                },
                now,
            );
        }

        let report = engine.emergency_stop_esc().await;
        assert_eq!(report.reason, EMERGENCY_STOP_ESC_REASON);
        assert_eq!(report.halted_threads, vec![t1.clone(), t2.clone()]);
        assert!(engine.is_emergency_stopped());
        assert!(
            engine
                .inner
                .lock()
                .await
                .leases
                .holders(&ThreadId::new("observer"), now)
                .is_empty(),
            "all active leases must be released on emergency stop"
        );

        // Readiness and availability diagnostics report EmergencyStopped.
        assert_eq!(
            engine.readiness(&t1).await,
            AppReadiness::NotReady {
                code: "computer_use_emergency_stopped",
                next_step: "Stopped computer use (Esc). Resume computer use explicitly before making a new request.",
            }
        );
        let diag = engine.availability_diagnostic(&t1).await;
        assert!(!diag.available);
        assert_eq!(diag.reason, AppAvailabilityReason::EmergencyStopped);
        assert_eq!(diag.message, EMERGENCY_STOP_ESC_REASON);

        // Subsequent calls across different threads and new runs are refused without auto-resuming.
        let mut next_turn = ctx(None, None);
        next_turn.thread = t2.clone();
        next_turn.run_id = RunId::new("run-next");
        let err = engine
            .call(next_turn.clone(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "computer_use_emergency_stopped");
        assert_eq!(err.effect(), Effect::NotSent);

        // Normal human-pause resume NEVER clears an Esc emergency stop.
        engine.pause().resume(now_ms());
        assert!(engine.is_emergency_stopped());
        let still_stopped = engine
            .call(next_turn.clone(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(still_stopped.code(), "computer_use_emergency_stopped");

        // Explicit human resume clears emergency stop cleanly.
        assert!(engine.resume_from_emergency_stop());
        assert!(!engine.is_emergency_stopped());
        let after_resume = engine
            .call(next_turn, AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(
            after_resume.code(),
            "computer_use_driver_missing",
            "after explicit resume, calls reach the normal driver path"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wait_for_grants_reports_helper_unreachable_without_false_permission_request() {
        let dir = tempfile::tempdir().unwrap();
        let exe = write_fake_mcp_executable(dir.path(), "silent-helper", "#!/bin/sh\nexit 1\n");
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("Silent.app"),
            executable: exe,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        let engine = helper_engine(desk.clone(), helper, dir.path());
        let mut c = ctx(None, None);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        let err = engine.wait_for_grants(&c).await.unwrap_err();
        assert_eq!(err.code(), "computer_use_helper_unreachable");
        assert_eq!(err.effect(), Effect::NotSent);
        assert!(
            desk.asked_permissions.lock().unwrap().is_empty(),
            "helper unreachable must never open a permission grant request"
        );
    }

    #[tokio::test]
    async fn driver_drop_releases_leases_and_unconfirmed_stop_fences_followups_until_recovery() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        let t1 = bound_ctx().thread;
        let t2 = ThreadId::new("other-thread");
        let now = now_ms();
        {
            let mut inner = engine.inner.lock().await;
            inner.leases.record_use(
                &t1,
                &AppNeed::App {
                    pid: 42,
                    window_id: 1,
                    app: Some("com.apple.TextEdit".into()),
                },
                now,
            );
            inner
                .approvals
                .answer(
                    &t1,
                    &bound_ctx().run_id,
                    "com.apple.TextEdit",
                    AppAnswer::AllowOnce,
                )
                .unwrap();
        }

        // Driver drop releases all leases cleanly so no app stays permanently stuck.
        engine.record_driver_drop().await;
        assert!(
            engine
                .inner
                .lock()
                .await
                .leases
                .holders(&t2, now)
                .is_empty(),
            "driver drop must release active leases"
        );

        // Unconfirmed driver stop fences effecting follow-up calls until recovery is confirmed.
        engine.record_unconfirmed_stop().await;
        assert!(engine.is_stop_fenced());
        let diag = engine.availability_diagnostic(&t1).await;
        assert!(!diag.available);
        assert_eq!(diag.reason, AppAvailabilityReason::DriverStopUnconfirmed);

        let fenced = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 10, "y": 10}))
            .await
            .unwrap_err();
        assert_eq!(fenced.code(), "driver_stop_unconfirmed");
        assert_eq!(fenced.effect(), Effect::NotSent);

        // Confirming recovery lifts the fence so calls proceed normally.
        engine.confirm_driver_recovery().await;
        assert!(!engine.is_stop_fenced());
        let recovered = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 10, "y": 10}))
            .await
            .unwrap_err();
        assert_eq!(
            recovered.code(),
            "computer_use_driver_missing",
            "fence lifted after recovery confirmation"
        );
    }

    #[tokio::test]
    async fn no_new_approval_request_is_opened_after_run_ends() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        let c = bound_ctx();
        desk.stopped.lock().unwrap().insert(c.thread.to_string());
        let err = engine
            .call(c, AppMethod::Click, json!({"x": 5, "y": 5}))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "run_ended");
        assert_eq!(err.effect(), Effect::NotSent);
        assert!(
            desk.asked.lock().unwrap().is_empty(),
            "must never open a new approval request after run ends"
        );
    }

    #[tokio::test]
    async fn availability_diagnostics_cover_disabled_paused_and_cursor_settings_sync() {
        let desk = Arc::new(Desk::default());
        let engine = Arc::new(CuaAppEngine::new(None, None, desk));
        let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
        engine.attach_settings(rx);
        let t = ThreadId::new("diag-thread");

        // Cursor settings synchronize while keeping theme and motion host-pinned.
        tx.send_modify(|s| {
            s.show_agent_cursor = true;
            s.cursor_name_label = goat2_contracts::CursorNameLabel::Always;
            s.cursor_window_border = false;
        });
        let cfg = engine.cursor_config();
        assert!(cfg.show_agent_cursor);
        assert_eq!(
            cfg.cursor_name_label,
            goat2_contracts::CursorNameLabel::Always
        );
        assert!(!cfg.cursor_window_border);
        assert_eq!(
            cfg.theme_id(),
            super::super::cursor_sync::HOST_CURSOR_THEME_ID
        );
        assert_eq!(
            cfg.motion_style(),
            super::super::cursor_sync::HOST_CURSOR_MOTION_STYLE
        );
        assert_eq!(
            cfg.motion_timing(),
            super::super::cursor_sync::HOST_CURSOR_MOTION_TIMING
        );
        assert!(cfg.show_session_label());

        // Agent toggle cannot exceed host show_agent_cursor=false.
        tx.send_modify(|s| s.show_agent_cursor = false);
        assert!(!engine.set_agent_cursor_enabled(true).await);

        // Human screen input pause surfaces PausedByHumanInput diagnostic.
        let now = now_ms();
        engine.pause().human_input(
            now,
            &[(now - 10, Some(super::super::input_log::InputKind::Pointer))],
        );
        let paused_diag = engine.availability_diagnostic(&t).await;
        assert!(!paused_diag.available);
        assert_eq!(
            paused_diag.reason,
            AppAvailabilityReason::PausedByHumanInput
        );
        assert!(paused_diag.message.contains("Paused, you used the screen"));

        // Disabled setting takes precedence.
        tx.send_modify(|s| s.computer_use_enabled = false);
        let disabled_diag = engine.availability_diagnostic(&t).await;
        assert!(!disabled_diag.available);
        assert_eq!(
            disabled_diag.reason,
            AppAvailabilityReason::DisabledInSettings
        );
    }

    /// The real driver through the engine: TextEdit bound, observed and typed into. Needs
    /// GOAT2_CUA_DRIVER and Accessibility for the app running the test; TextEdit is opened with
    /// a new document first (open -n, goat-cu #338).
    #[tokio::test]
    #[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER and Accessibility for the launching app"]
    async fn textedit_through_the_engine() {
        let state = tempfile::tempdir().unwrap();
        let launch = DriverLaunch::from_env(state.path().join("cua")).expect("GOAT2_CUA_DRIVER");
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
        let textedit_pids = |value: &Value| -> BTreeSet<u64> {
            value["apps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["bundle_id"] == "com.apple.TextEdit")
                .filter_map(|a| a["pid"].as_u64())
                .collect()
        };
        let list_apps = || engine.call(ctx(None, None), AppMethod::ListApps, json!({}));
        let before = textedit_pids(&list_apps().await.expect("list_apps").value);
        // A document of its own, so the new instance opens a document window (with nothing to
        // restore, TextEdit opens an open panel instead).
        let doc = state.path().join("goat-engine-live.txt");
        std::fs::write(&doc, "before").unwrap();
        std::process::Command::new("open")
            .args(["-n", "-a", "TextEdit"])
            .arg(&doc)
            .status()
            .unwrap();
        // Bounded wait (10 s) for the process this test opened and its window (TextEdit lists
        // under its localized name; other instances are left alone).
        let started = std::time::Instant::now();
        let (pid, window_id) = loop {
            if started.elapsed() > Duration::from_secs(10) {
                // Leave no instance behind on this path either.
                for pid in
                    textedit_pids(&list_apps().await.expect("list_apps").value).difference(&before)
                {
                    let _ = std::process::Command::new("kill")
                        .args(["-9", &pid.to_string()])
                        .status();
                }
                panic!("the TextEdit this test opened never showed a window");
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            let Some(pid) = textedit_pids(&list_apps().await.expect("list_apps").value)
                .difference(&before)
                .next()
                .copied()
            else {
                continue;
            };
            let windows = engine
                .call(ctx(None, None), AppMethod::ListWindows, json!({}))
                .await
                .expect("list_windows");
            if let Some(window_id) = windows.value["windows"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|w| {
                    // The document window, once it is on screen (a placeholder with empty
                    // bounds comes first).
                    w["pid"].as_u64() == Some(pid)
                        && w["layer"] == 0
                        && w["is_on_screen"] == true
                        && w["bounds"]["width"]
                            .as_f64()
                            .is_some_and(|width| width > 0.0)
                })
                .and_then(|w| w["window_id"].as_u64())
            {
                break (pid, window_id);
            }
        };
        /// Kills the instance this test opened however the test ends (a panic included).
        struct KillOnDrop(u64);
        impl Drop for KillOnDrop {
            fn drop(&mut self) {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &self.0.to_string()])
                    .status();
            }
        }
        let _kill = KillOnDrop(pid);
        async {
            let bound = engine
                .call(
                    ctx(None, None),
                    AppMethod::BindApp,
                    json!({"bundle_id": "com.apple.TextEdit", "window_id": window_id}),
                )
                .await
                .expect("bind_app");
            assert_eq!(bound.value["binding"]["pid"].as_u64(), Some(pid));
            let target = json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
            let at = |call_id| {
                let mut c = ctx(
                    Some(AppBinding { pid: pid as i64, window_id }),
                    Some(target.clone()),
                );
                c.call_id = call_id;
                c
            };
            let observed = engine
                .call(at(2), AppMethod::GetWindowState, json!({}))
                .await
                .expect("observe");
            assert!(observed.value.is_object());
            let typed = engine
                .call(at(3), AppMethod::TypeText, json!({"text": "GOAT engine"}))
                .await
                .expect("type_text");
            eprintln!("typed: {} ({:?})", typed.value, typed.effect);
            assert_ne!(typed.effect, Effect::NotSent, "{:?}", typed.value);
            // verify_state is the same read as get_window_state.
            let verified = engine
                .call(at(4), AppMethod::VerifyState, json!({}))
                .await
                .expect("verify_state");
            assert!(verified.value["observationId"].is_string(), "{}", verified.value);
            // app.waitFor: the text area exists, read through verify_state (nothing sent).
            let waited = engine
                .call(
                    at(4),
                    AppMethod::WaitFor,
                    json!({"role": "AXTextArea", "timeoutMs": 2000}),
                )
                .await
                .expect("wait_for");
            assert_eq!(waited.effect, Effect::NotSent);
            assert_eq!(waited.value["met"], true, "{}", waited.value);
            // select_text on the text area of that read.
            let area = verified.value["elements"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|e| e["role"] == "AXTextArea")
                .unwrap_or_else(|| panic!("a text area in {}", verified.value));
            let element_ref = area["ref"].clone();
            let selected = engine
                .call(
                    at(5),
                    AppMethod::SelectText,
                    json!({"elementRef": element_ref, "text": "GOAT engine"}),
                )
                .await
                .expect("select_text");
            eprintln!("select_text: {} ({:?})", selected.value, selected.effect);
            assert_ne!(selected.effect, Effect::NotSent, "{:?}", selected.value);
        }
        .await;
    }

    /// A screenshot through the engine: the picture travels beside the value as an AppImage
    /// whose ref is the value's imageRef. Needs Screen Recording for the app running the test as
    /// well (an agent shell usually has none: the driver then answers that neither tree nor
    /// screenshot succeeded).
    #[tokio::test]
    #[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER, Accessibility and Screen Recording for the launching app"]
    async fn textedit_screenshot_through_the_engine() {
        let state = tempfile::tempdir().unwrap();
        let launch = DriverLaunch::from_env(state.path().join("cua")).expect("GOAT2_CUA_DRIVER");
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
        let textedit_pids = |value: &Value| -> BTreeSet<u64> {
            value["apps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["bundle_id"] == "com.apple.TextEdit")
                .filter_map(|a| a["pid"].as_u64())
                .collect()
        };
        let list_apps = || engine.call(ctx(None, None), AppMethod::ListApps, json!({}));
        let before = textedit_pids(&list_apps().await.expect("list_apps").value);
        std::process::Command::new("open")
            .args(["-n", "-a", "TextEdit"])
            .status()
            .unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        // The process this test opened (TextEdit lists under its localized name; other
        // instances are left alone).
        let pid = *textedit_pids(&list_apps().await.expect("list_apps").value)
            .difference(&before)
            .next()
            .expect("the TextEdit this test opened");
        let windows = engine
            .call(ctx(None, None), AppMethod::ListWindows, json!({}))
            .await
            .expect("list_windows");
        let window_id = windows.value["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["pid"].as_u64() == Some(pid) && w["layer"] == 0)
            .and_then(|w| w["window_id"].as_u64())
            .expect("a window of the TextEdit this test opened");
        let result = async {
            let bound = engine
                .call(
                    ctx(None, None),
                    AppMethod::BindApp,
                    json!({"bundle_id": "com.apple.TextEdit", "window_id": window_id}),
                )
                .await
                .expect("bind_app");
            assert_eq!(bound.value["binding"]["pid"].as_u64(), Some(pid));
            let target = json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
            let at = |call_id| {
                let mut c = ctx(
                    Some(AppBinding { pid: pid as i64, window_id }),
                    Some(target.clone()),
                );
                c.call_id = call_id;
                c
            };
            let observed = engine
                .call(at(2), AppMethod::GetWindowState, json!({}))
                .await
                .expect("observe");
            assert!(observed.value.is_object());
            let shot = engine
                .call(at(4), AppMethod::Screenshot, json!({}))
                .await
                .expect("screenshot");
            let image = shot.image.expect("a picture");
            assert_eq!(shot.value["imageRef"], json!(image.image_ref));
            assert!(image.well_formed() && !image.bytes.is_empty(), "{image:?}");
            eprintln!("screenshot: {image:?}");
        }
        .await;
        // Close only the instance this test opened (its unsaved document included).
        let _ = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status();
        result
    }

    /// The real driver through the engine: launch_app with bind: true (Calculator), the window
    /// it opened bound and observed. Needs GOAT2_CUA_DRIVER and Accessibility for the app
    /// running the test.
    #[tokio::test]
    #[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER and Accessibility for the launching app"]
    async fn calculator_launch_through_the_engine() {
        let state = tempfile::tempdir().unwrap();
        let launch = DriverLaunch::from_env(state.path().join("cua")).expect("GOAT2_CUA_DRIVER");
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(Some(launch), None, desk);
        let running_before = std::process::Command::new("pgrep")
            .args(["-x", "Calculator"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        let launched = engine
            .call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.calculator", "bind": true}),
            )
            .await
            .expect("launch_app");
        eprintln!("launched: {}", launched.value);
        let pid = launched.value["binding"]["pid"]
            .as_i64()
            .expect("a binding pid");
        let window_id = launched.value["binding"]["windowId"]
            .as_u64()
            .expect("a binding window");
        assert_ne!(launched.effect, Effect::NotSent);
        let target = json!({"id": "calc", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
        let mut at = ctx(Some(AppBinding { pid, window_id }), Some(target));
        at.call_id = 2;
        let observed = engine.call(at, AppMethod::GetWindowState, json!({})).await;
        if !running_before {
            let _ = std::process::Command::new("kill")
                .arg(pid.to_string())
                .status();
        }
        assert!(observed.expect("observe").value.is_object());
    }

    /// The AppImage obligation (owner ruling): no picture while a secure field is focused. An
    /// osascript dialog with a hidden answer holds secure input while it is up.
    #[tokio::test]
    #[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER and Accessibility for the launching app"]
    async fn no_picture_while_a_secure_field_is_focused() {
        let state = tempfile::tempdir().unwrap();
        let launch = DriverLaunch::from_env(state.path().join("cua")).expect("GOAT2_CUA_DRIVER");
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(Some(launch), None, desk);
        let launched = engine
            .call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.calculator", "bind": true}),
            )
            .await
            .expect("launch_app");
        let pid = launched.value["binding"]["pid"].as_i64().unwrap();
        let window_id = launched.value["binding"]["windowId"].as_u64().unwrap();
        let mut dialog = std::process::Command::new("osascript")
            .args([
                "-e",
                "display dialog \"GOAT secure-field test\" default answer \"\" with hidden answer giving up after 20",
            ])
            .spawn()
            .unwrap();
        // Wait (bounded) for the dialog's secure field to take secure input.
        let mut on = false;
        for _ in 0..100 {
            if secure_input_active() {
                on = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let target = json!({"id": "calc", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
        let shot = engine
            .call(
                ctx(Some(AppBinding { pid, window_id }), Some(target)),
                AppMethod::Screenshot,
                json!({}),
            )
            .await;
        let _ = dialog.kill();
        let _ = dialog.wait();
        let _ = std::process::Command::new("kill")
            .arg(pid.to_string())
            .status();
        assert!(on, "the dialog's secure field never turned secure input on");
        let error = shot.expect_err("no picture under secure input");
        assert_eq!(error.code(), "secure_input_active");
        assert!(error.nothing_sent());
    }

    #[cfg(unix)]
    fn write_fake_mcp_executable(
        dir: &std::path::Path,
        name: &str,
        script_body: &str,
    ) -> std::path::PathBuf {
        let path = dir.join(name);
        super::super::test_script::write_fake_executable(&path, script_body);
        path
    }

    #[cfg(unix)]
    fn fake_mcp_driver_script(
        version: &str,
        helper_bundle_id: Option<&str>,
        log_path: &std::path::Path,
        extra_handlers: &str,
    ) -> String {
        let hello_stmt = match helper_bundle_id {
            Some(bid) => format!(
                "sys.stderr.write(json.dumps({{'type':'hello','protocol':1,'pid':os.getpid(),'bundleId':'{bid}','features':['watch','sessions','overlayAck']}}) + '\\n')\nsys.stderr.flush()"
            ),
            None => String::new(),
        };
        format!(
            r#"#!/usr/bin/env python3
import json, os, socket, sys, threading, time

LOG_PATH = {log_path:?}
READY_PATH = {ready_path:?}
{hello_stmt}

ACTIVE_CONN = [None]

def log_event(obj):
    with open(LOG_PATH, "a") as f:
        f.write(json.dumps(obj) + "\n")
        f.flush()

def send(obj):
    conn = ACTIVE_CONN[0]
    if conn is not None:
        if isinstance(obj, dict) and "result" in obj:
            wire = {{"ok": True, "result": obj["result"]}}
        elif isinstance(obj, dict) and "error" in obj:
            err = obj["error"]
            msg = err.get("message", "error") if isinstance(err, dict) else str(err)
            wire = {{"ok": False, "error": msg}}
        else:
            wire = obj
        try:
            conn.sendall((json.dumps(wire) + "\n").encode("utf-8"))
        except OSError:
            pass
        return
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def overlay_fd():
    if "--overlay-fd" in sys.argv:
        idx = sys.argv.index("--overlay-fd")
        if idx + 1 < len(sys.argv):
            return int(sys.argv[idx + 1])
    return 3

def ok_result(structured, content=None):
    return {{
        "content": content if content is not None else [{{"type": "text", "text": "ok"}}],
        "structuredContent": structured,
        "isError": False,
    }}

def err_result(structured, text="err"):
    return {{
        "content": [{{"type": "text", "text": text}}],
        "structuredContent": structured,
        "isError": True,
    }}

def iter_requests():
    if "serve" in sys.argv and "--socket" in sys.argv:
        sock_path = sys.argv[sys.argv.index("--socket") + 1]
        stop_event = threading.Event()
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(sock_path)
        srv.listen(16)
        srv.settimeout(0.05)

        def watch_stdin():
            try:
                sys.stdin.read()
            finally:
                stop_event.set()

        threading.Thread(target=watch_stdin, daemon=True).start()
        seen_turns = set()
        try:
            while not stop_event.is_set():
                try:
                    conn, _ = srv.accept()
                except socket.timeout:
                    continue
                except OSError:
                    break
                with conn:
                    data = b""
                    while b"\n" not in data:
                        chunk = conn.recv(65536)
                        if not chunk:
                            break
                        data += chunk
                    if not data:
                        continue
                    req = json.loads(data.decode("utf-8").strip())
                    method = req.get("method")
                    if method == "metadata":
                        resp = {{
                            "ok": True,
                            "result": {{
                                "driver_version": "{version}",
                                "embedded": True,
                                "pid": os.getpid(),
                            }},
                        }}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                        with open(READY_PATH, "w") as ready:
                            ready.write(str(os.getpid()))
                    elif method == "call":
                        ACTIVE_CONN[0] = conn
                        try:
                            yield (1, req.get("name") or "", req.get("args") or {{}})
                        finally:
                            ACTIVE_CONN[0] = None
                    elif method == "turn_ended":
                        t_args = req.get("args") or {{}}
                        log_event({{"daemon_method": "turn_ended", "args": t_args}})
                        key = (t_args.get("session_id"), t_args.get("turn_id"))
                        replay = key in seen_turns
                        seen_turns.add(key)
                        resp = {{
                            "ok": True,
                            "result": {{
                                "session_id": t_args.get("session_id", ""),
                                "turn_id": t_args.get("turn_id", ""),
                                "reason": t_args.get("reason", "stop"),
                                "idempotent_replay": replay,
                                "released_held_inputs": 0 if replay else 1,
                                "released_leases": 0 if replay else 1,
                                "cursor_parked": True,
                                "handles_closed": True,
                            }},
                        }}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    elif method == "host_cursor_frame":
                        c_args = req.get("args") or {{}}
                        log_event({{"daemon_method": "host_cursor_frame", "args": c_args}})
                        resp = {{"ok": True, "result": {{"outcome": "applied"}}}}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    elif method == "host_cursor_forget":
                        c_args = req.get("args") or {{}}
                        log_event({{"daemon_method": "host_cursor_forget", "args": c_args}})
                        resp = {{"ok": True, "result": {{"forgotten": True}}}}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    elif method == "shutdown":
                        resp = {{"ok": True, "result": {{"shutdown": True}}}}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                        stop_event.set()
                        break
                    else:
                        resp = {{"ok": False, "error": f"Unknown method: {{method}}"}}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
        finally:
            srv.close()
            try:
                os.unlink(sock_path)
            except FileNotFoundError:
                pass
        return

    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        msg = json.loads(line)
        method = msg.get("method")
        req_id = msg.get("id")
        if method == "initialize":
            send({{
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {{
                    "protocolVersion": "2025-03-26",
                    "capabilities": {{"tools": {{}}}},
                    "serverInfo": {{"name": "cua-driver", "version": "{version}"}},
                }},
            }})
            with open(READY_PATH, "w") as ready:
                ready.write(str(os.getpid()))
        elif method == "notifications/initialized":
            continue
        elif method == "tools/call":
            params = msg.get("params", {{}})
            yield (req_id, params.get("name", ""), params.get("arguments", {{}}))

for req_id, name, args in iter_requests():
    if True:
        log_event({{"tool": name, "args": args}})
        handled = False
{extra_handlers}
        if handled:
            continue
        if name == "start_session":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host")}})}})
        elif name == "set_agent_cursor_theme":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host"), "theme": {{"id": args.get("theme_id", "goat.default")}}}})}})
        elif name == "set_agent_cursor_motion":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host"), "motion": {{"style": "signature_arc", "timing": "steady"}}}})}})
        elif name == "set_agent_cursor_badge":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host"), "badge": {{"show_session_label": args.get("show_session_label", False)}}}})}})
        elif name == "set_agent_cursor_enabled":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host"), "enabled": bool(args.get("enabled", True))}})}})
        elif name == "list_apps":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"apps": [{{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}}]}})}})
        elif name == "list_windows":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"windows": [{{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}]}})}})
        elif name == "click":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"status": "ok", "dispatched": True, "effect": "confirmed", "focused": True}})}})
        else:
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{}})}})
"#,
            log_path = log_path.display().to_string(),
            ready_path = log_path
                .with_extension("initialize-ready")
                .display()
                .to_string(),
        )
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn helper_fd3_person_stop_immediately_triggers_emergency_stop_and_kills_inflight_call() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let ready = dir.path().join("inflight.ready");
        let trigger = dir.path().join("send-stop.trigger");
        let overlay_log = dir.path().join("overlay.jsonl");
        let extra = format!(
            r#"
        if name == "list_apps":
            import threading
            def watch_overlay():
                try:
                    with os.fdopen(os.dup(overlay_fd()), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open({overlay_log:?}, "a") as of:
                                of.write(ov_line)
                                of.flush()
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
            with open({ready:?}, "w") as rf:
                rf.write("ready\n")
                rf.flush()
            while not os.path.exists({trigger:?}):
                time.sleep(0.01)
            os.write(overlay_fd(), b'{{"personStop":"person_esc"}}\n')
            # Block until killed by the host's immediate emergency stop.
            time.sleep(30)
            handled = True
"#,
            ready = ready.display().to_string(),
            trigger = trigger.display().to_string(),
            overlay_log = overlay_log.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-fd3", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        let observed_states = Arc::new(std::sync::Mutex::new(Vec::new()));
        {
            let observed = observed_states.clone();
            engine.set_control_state_observer(Arc::new(move |state| {
                observed.lock().unwrap().push(state);
            }));
        }

        let eng = engine.clone();
        let inflight = tokio::spawn(async move {
            let mut c = ctx(None, None);
            c.deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            eng.call(c, AppMethod::ListApps, json!({})).await
        });

        // Wait for the fake helper to prove `list_apps` is actively in-flight.
        let wait_start = std::time::Instant::now();
        while !ready.exists() {
            assert!(
                wait_start.elapsed() < Duration::from_secs(30),
                "fake helper never entered in-flight list_apps"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        // Now trigger `{"personStop":"person_esc"}\n` over fd 3 and arm a tight latency check.
        let stop_armed = std::time::Instant::now();
        std::fs::write(&trigger, "go\n").unwrap();

        let call_outcome = tokio::time::timeout(Duration::from_secs(5), inflight)
            .await
            .expect("fd 3 personStop must immediately abort the 30s in-flight call")
            .expect("task joined");
        assert!(
            call_outcome.is_err(),
            "in-flight call must fail when stopped"
        );
        assert!(
            stop_armed.elapsed() < Duration::from_secs(5),
            "abort took {:?}",
            stop_armed.elapsed()
        );
        assert!(engine.is_emergency_stopped());
        let state = engine.emergency_stop_state().expect("emergency stop state");
        assert_eq!(state.reason, EMERGENCY_STOP_ESC_REASON);

        let seen = observed_states.lock().unwrap().clone();
        assert!(
            seen.iter()
                .any(|s| s.emergency_stopped
                    && s.reason.as_deref() == Some(EMERGENCY_STOP_ESC_REASON)),
            "control state observer must receive live emergency stop: {seen:?}"
        );
    }

    /// A grouped input's cell marker (batch: {index, size}) never reaches the driver: v1
    /// DesktopInputPlan.ts:56 strips it and the pinned driver refuses unknown arguments, so every
    /// Promise.all group of app inputs failed "The call's arguments are not valid" (owner
    /// 2026-12-03, Calculator 2+3).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_grouped_inputs_batch_marker_never_reaches_the_driver() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, "");
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-batch", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        engine
            .call(
                bound_ctx(),
                AppMethod::PressKey,
                json!({"key": "a", "batch": {"index": 0, "size": 2}}),
            )
            .await
            .expect("press_key in a group");
        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let press = logged
            .iter()
            .find(|e| e["tool"] == "press_key")
            .expect("press_key reached the driver");
        assert!(press["args"].get("batch").is_none(), "{press}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cursor_sync_runs_once_per_driver_generation_even_when_optional_badge_tool_fails() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "set_agent_cursor_badge":
            send({"jsonrpc": "2.0", "id": req_id, "result": err_result({"code": "unsupported"}, "badge unsupported")})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-sync", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
        )
        .await
        .expect("first list_apps");
        let _ = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect("second list_apps");

        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let count = |tool: &str| {
            logged
                .iter()
                .filter(|e| e["tool"].as_str() == Some(tool))
                .count()
        };
        assert_eq!(
            count("start_session"),
            1,
            "start_session must run once on startup"
        );
        assert_eq!(
            count("set_agent_cursor_theme"),
            1,
            "theme must not repeat on second call"
        );
        assert_eq!(
            count("set_agent_cursor_motion"),
            1,
            "motion must not repeat on second call"
        );
        assert_eq!(
            count("set_agent_cursor_badge"),
            1,
            "failed optional badge must not repeat on every call"
        );
        assert_eq!(
            count("set_agent_cursor_enabled"),
            1,
            "enabled must not repeat on second call"
        );
        assert_eq!(count("list_apps"), 2);

        let expected_session = super::super::cursor_sync::host_cursor_session_for_generation(1);
        let start_call = logged
            .iter()
            .find(|e| e["tool"].as_str() == Some("start_session"))
            .unwrap();
        assert_eq!(
            start_call["args"]["session"].as_str(),
            Some(expected_session.as_str())
        );
        for cursor_tool in [
            "set_agent_cursor_theme",
            "set_agent_cursor_motion",
            "set_agent_cursor_badge",
            "set_agent_cursor_enabled",
        ] {
            let entry = logged
                .iter()
                .find(|e| e["tool"].as_str() == Some(cursor_tool))
                .unwrap();
            assert_eq!(
                entry["args"]["session"].as_str(),
                Some(expected_session.as_str()),
                "{cursor_tool} must carry generation-scoped host session"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dead_driver_during_screenshot_cursor_hide_is_evicted_and_recovers_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let crash_marker = dir.path().join("crashed-once");
        // Tiny valid 1x1 PNG (base64) for successful second capture.
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
        let extra = format!(
            r#"
        if name == "set_agent_cursor_enabled" and args.get("enabled") is False:
            if not os.path.exists({crash_marker:?}):
                with open({crash_marker:?}, "w") as cf:
                    cf.write("crashed\n")
                    cf.flush()
                sys.exit(1)
        elif name == "get_window_state":
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": [
                    {{"type": "text", "text": "window"}},
                    {{"type": "image", "mimeType": "image/png", "data": "{png_b64}"}}
                ],
                "structuredContent": {{
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True,
                    "snapshot_id": "snap-1",
                    "elements": [
                        {{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}
                    ]
                }},
                "isError": False
            }}}})
            handled = True
"#,
            crash_marker = crash_marker.display().to_string(),
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-hide-crash", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        let gen_before = engine.inner.lock().await.generation;

        // First screenshot crashes the driver during cursor hide -> fails closed AND evicts driver.
        let err = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "cursor_hide_unconfirmed");
        assert!(
            engine.inner.lock().await.driver.is_none(),
            "dead driver must be evicted after hide transport loss"
        );

        // Next screenshot spawns a fresh driver (higher generation) and succeeds cleanly.
        let shot = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx_from(bound_ctx()),
                AppMethod::Screenshot,
                json!({}),
            ),
        )
        .await
        .expect("second screenshot recovers with fresh driver");
        assert!(shot.image.is_some());
        assert!(engine.inner.lock().await.generation > gen_before);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn emergency_stop_all_immediately_kills_inflight_call_before_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let ready = dir.path().join("slow-call.ready");
        let extra = format!(
            r#"
        if name == "list_apps":
            with open({ready:?}, "w") as rf:
                rf.write("ready\n")
                rf.flush()
            time.sleep(30)
            handled = True
"#,
            ready = ready.display().to_string(),
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-slow", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));

        let eng = engine.clone();
        let inflight = tokio::spawn(async move {
            let mut c = ctx(None, None);
            c.deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            eng.call(c, AppMethod::ListApps, json!({})).await
        });

        let wait_start = std::time::Instant::now();
        while !ready.exists() {
            assert!(
                wait_start.elapsed() < Duration::from_secs(30),
                "fake driver never started slow list_apps"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        let stop_started = std::time::Instant::now();
        let report = tokio::time::timeout(
            Duration::from_secs(5),
            engine.emergency_stop_all(EMERGENCY_STOP_ESC_REASON),
        )
        .await
        .expect("emergency_stop_all must not wait for 30s call deadline");
        assert_eq!(report.reason, EMERGENCY_STOP_ESC_REASON);
        let call_outcome = tokio::time::timeout(Duration::from_secs(5), inflight)
            .await
            .expect("in-flight call must abort immediately")
            .expect("task joined");
        assert!(call_outcome.is_err());
        assert!(
            stop_started.elapsed() < Duration::from_secs(5),
            "emergency stop took {:?}",
            stop_started.elapsed()
        );
        assert!(engine.is_emergency_stopped());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn slow_call_timeout_preserves_leases_while_dead_driver_drops_them() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let mode_file = dir.path().join("key-mode");
        std::fs::write(&mode_file, "fast").unwrap();
        let extra = format!(
            r#"
        if name == "press_key":
            mode = open({mode_file:?}).read().strip()
            if mode == "slow":
                time.sleep(2.5)
                send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"status": "ok", "dispatched": True, "effect": "confirmed", "focused": True}})}})
                handled = True
            elif mode == "crash":
                sys.exit(1)
            else:
                send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"status": "ok", "dispatched": True, "effect": "confirmed", "focused": True}})}})
                handled = True
"#,
            mode_file = mode_file.display().to_string(),
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-leases", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let bind_for = |thread: &str| {
            let mut c = ctx(None, None);
            c.thread = ThreadId::new(thread);
            c
        };
        let key_for = |thread: &str, timeout: Duration| {
            let mut c = bound_ctx();
            c.thread = ThreadId::new(thread);
            c.deadline = tokio::time::Instant::now() + timeout;
            c
        };

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx_from(bind_for("thread-a")),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind A");
        // The second thread admits the same app, so this call reuses the running driver.
        let _ = engine
            .call(
                bind_for("thread-b"),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            )
            .await
            .expect("bind B");

        // Thread A acquires a lease with a fast window-scoped press_key.
        let _ = engine
            .call(
                key_for("thread-a", Duration::from_secs(5)),
                AppMethod::PressKey,
                json!({"key": "a"}),
            )
            .await
            .expect("fast press_key acquires lease");

        // Next call from Thread A times out while the driver stays alive.
        std::fs::write(&mode_file, "slow").unwrap();
        let timeout_err = engine
            .call(
                key_for("thread-a", Duration::from_millis(250)),
                AppMethod::PressKey,
                json!({"key": "a"}),
            )
            .await
            .unwrap_err();
        assert_eq!(timeout_err.code(), "unknown_outcome");
        assert!(
            engine.inner.lock().await.driver.is_some(),
            "live driver must stay cached after a single slow call timeout"
        );

        // Thread A's lease MUST still be held: Thread B cannot steal the app!
        let busy_err = engine
            .call(
                key_for("thread-b", Duration::from_secs(5)),
                AppMethod::PressKey,
                json!({"key": "a"}),
            )
            .await
            .unwrap_err();
        assert_eq!(
            busy_err.code(),
            "app_busy",
            "single slow call timeout must NOT drop Thread A's lease"
        );

        // Now crash the driver on Thread A's next call -> dead driver MUST be evicted and leases dropped.
        std::fs::write(&mode_file, "crash").unwrap();
        let crash_err = engine
            .call(
                key_for("thread-a", Duration::from_secs(5)),
                AppMethod::PressKey,
                json!({"key": "a"}),
            )
            .await
            .unwrap_err();
        assert_eq!(crash_err.code(), "unknown_outcome");
        assert!(
            engine.inner.lock().await.driver.is_none(),
            "crashed driver must be evicted"
        );

        // After driver drop, leases are cleared and Thread B can cleanly acquire the app on a fresh driver.
        std::fs::write(&mode_file, "fast").unwrap();
        let recovered = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx_from(key_for("thread-b", Duration::from_secs(5))),
                AppMethod::PressKey,
                json!({"key": "a"}),
            ),
        )
        .await
        .expect("thread-b recovers after dead driver drops leases");
        assert_eq!(recovered.effect, Effect::Started);
    }

    #[tokio::test]
    async fn cursor_badge_tracks_pending_approvals_and_multi_thread_leases() {
        let desk = Arc::new(Desk::default());
        let engine = engine_with_binding(desk.clone()).await;
        assert!(!engine.cursor_config().waiting_for_user);
        assert_eq!(engine.cursor_config().active_bots, 1);

        // Trigger an app approval request -> waiting_for_user flips true so minimal badge shows.
        let err = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "app_needs_approval");
        assert!(engine.cursor_config().waiting_for_user);
        assert!(engine.cursor_config().show_session_label());

        // Approve the app -> waiting_for_user clears on next check.
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let _ = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
            .await;
        assert!(!engine.cursor_config().waiting_for_user);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn forwarded_calls_and_cursor_controls_share_host_cursor_session() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("session-calls.jsonl");
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
        let extra = format!(
            r#"
        if "_sessions" not in globals():
            globals()["_sessions"] = {{}}
        sessions = globals()["_sessions"]
        has_session = "session" in args
        session_key = args.get("session") or "mcp-implicit"
        session_state = sessions.setdefault(session_key, {{"enabled": True, "theme": None, "motion": None, "badge": None}})
        if name == "set_agent_cursor_theme":
            session_state["theme"] = args.get("theme_id")
        elif name == "set_agent_cursor_motion":
            session_state["motion"] = args.get("style")
        elif name == "set_agent_cursor_badge":
            session_state["badge"] = args.get("show_session_label")
        elif name == "set_agent_cursor_enabled":
            session_state["enabled"] = bool(args.get("enabled", True))
        log_event({{
            "event": "session_audit",
            "tool": name,
            "has_session": has_session,
            "session": session_key,
            "session_enabled": session_state["enabled"],
        }})
        if name == "get_window_state":
            content = [{{"type": "text", "text": "window"}}]
            if args.get("include_screenshot"):
                content.append({{"type": "image", "mimeType": "image/png", "data": "{png_b64}"}})
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": content,
                "structuredContent": {{
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True,
                    "snapshot_id": "snap-1",
                    "elements": [
                        {{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}
                    ]
                }},
                "isError": False
            }}}})
            handled = True
        elif name == "launch_app":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"launched": True, "pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}})}})
            handled = True
"#
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-session", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
        )
        .await
        .expect("list_apps");
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        let _ = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("get_window_state");
        let shot = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot");
        assert!(shot.image.is_some());
        let element_ref = shot.value["elements"][0]["ref"].clone();
        let _ = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": element_ref}),
            )
            .await
            .expect("click");
        let _ = engine
            .call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.TextEdit"}),
            )
            .await
            .expect("launch_app");

        let audits: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|e| e.get("event").and_then(Value::as_str) == Some("session_audit"))
            .collect();

        // Sessionless discovery tools must never receive `"session"`.
        for entry in audits
            .iter()
            .filter(|e| matches!(e["tool"].as_str(), Some("list_apps" | "list_windows")))
        {
            assert_eq!(
                entry["has_session"],
                Value::Bool(false),
                "{} must not include session field: {entry}",
                entry["tool"]
            );
        }

        // Every cursor control, observe, click, and launch call must use the active driver
        // generation's scoped host session (`goat-host-<gen>`) and never split across
        // `"mcp-implicit"`. `bind_app` starts generation 1 for `list_apps`, then admits TextEdit
        // and starts generation 2 (`goat-host-2`) for observe/screenshot/click/launch.
        let gen1_session = super::super::cursor_sync::host_cursor_session_for_generation(1);
        let gen2_session = super::super::cursor_sync::host_cursor_session_for_generation(2);
        let allowed_sessions = [gen1_session.as_str(), gen2_session.as_str()];
        let session_tools = [
            "start_session",
            "set_agent_cursor_theme",
            "set_agent_cursor_motion",
            "set_agent_cursor_badge",
            "set_agent_cursor_enabled",
            "get_window_state",
            "click",
            "launch_app",
        ];
        for tool in session_tools {
            let matching: Vec<&Value> = audits
                .iter()
                .filter(|e| e["tool"].as_str() == Some(tool))
                .collect();
            assert!(!matching.is_empty(), "expected at least one {tool} call");
            for entry in matching {
                assert_eq!(
                    entry["has_session"],
                    Value::Bool(true),
                    "{tool} must carry explicit session: {entry}"
                );
                let session = entry["session"].as_str().unwrap_or("");
                if matches!(tool, "get_window_state" | "click" | "launch_app") {
                    assert_eq!(
                        session, gen2_session,
                        "{tool} must share generation 2 host session, never mcp-implicit: {entry}"
                    );
                } else {
                    assert!(
                        allowed_sessions.contains(&session),
                        "{tool} must use generation-scoped host session, never mcp-implicit: {entry}"
                    );
                }
            }
        }

        // Verify screenshot's get_window_state executed while goat-host cursor was hidden, and
        // click executed while goat-host cursor was enabled.
        let click_entry = audits
            .iter()
            .find(|e| e["tool"].as_str() == Some("click"))
            .unwrap();
        assert_eq!(click_entry["session_enabled"], Value::Bool(true));

        let observe_entries: Vec<&Value> = audits
            .iter()
            .filter(|e| e["tool"].as_str() == Some("get_window_state"))
            .collect();
        assert!(
            observe_entries
                .iter()
                .any(|e| e["session_enabled"] == Value::Bool(false)),
            "screenshot get_window_state must observe goat-host cursor disabled: {observe_entries:?}"
        );
        let last_enabled = audits
            .iter()
            .rev()
            .find(|e| e["tool"].as_str() == Some("set_agent_cursor_enabled"))
            .unwrap();
        assert_eq!(last_enabled["session_enabled"], Value::Bool(true));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn helper_fd3_person_stop_ignored_when_idle_and_triggers_when_active() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let helper_ready = dir.path().join("helper.ready");
        let idle_trigger = dir.path().join("idle-esc.trigger");
        let idle_ack = dir.path().join("idle-esc.ack");
        let active_trigger = dir.path().join("active-esc.trigger");
        let active_ack = dir.path().join("active-esc.ack");
        let extra = format!(
            r#"
        if "_esc_watcher_started" not in globals():
            globals()["_esc_watcher_started"] = True
            import threading
            def watch_triggers():
                with open({helper_ready:?}, "w") as rf:
                    rf.write("ready\n")
                    rf.flush()
                idle_sent = False
                active_sent = False
                while not active_sent:
                    if not idle_sent and os.path.exists({idle_trigger:?}):
                        os.write(overlay_fd(), b'{{"personStop":"person_esc"}}\n')
                        with open({idle_ack:?}, "w") as af:
                            af.write("sent\n")
                            af.flush()
                        idle_sent = True
                    if not active_sent and os.path.exists({active_trigger:?}):
                        os.write(overlay_fd(), b'{{"personStop":"person_esc"}}\n')
                        with open({active_ack:?}, "w") as af:
                            af.write("sent\n")
                            af.flush()
                        active_sent = True
                    time.sleep(0.01)
            threading.Thread(target=watch_triggers, daemon=True).start()
"#,
            helper_ready = helper_ready.display().to_string(),
            idle_trigger = idle_trigger.display().to_string(),
            idle_ack = idle_ack.display().to_string(),
            active_trigger = active_trigger.display().to_string(),
            active_ack = active_ack.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-idle-esc", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        let observed_states = Arc::new(std::sync::Mutex::new(Vec::new()));
        {
            let observed = observed_states.clone();
            engine.set_control_state_observer(Arc::new(move |state| {
                observed.lock().unwrap().push(state);
            }));
        }

        // Start the cached driver via list_apps; after it finishes, computer use is idle
        // (no in-flight call and active_until == 0).
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
        )
        .await
        .expect("initial list_apps");
        let wait_start = std::time::Instant::now();
        while !helper_ready.exists() {
            assert!(
                wait_start.elapsed() < Duration::from_secs(10),
                "fake helper watcher never started"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let gen_before = engine.inner.lock().await.generation;

        // Send routine Esc over fd 3 while completely idle -> must be IGNORED and driver kept alive.
        std::fs::write(&idle_trigger, "go\n").unwrap();
        let ack_start = std::time::Instant::now();
        while !idle_ack.exists() {
            assert!(
                ack_start.elapsed() < Duration::from_secs(10),
                "idle Esc trigger not acknowledged"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !engine.is_emergency_stopped(),
            "routine Esc while idle must NOT enter emergency stop"
        );
        assert!(
            observed_states.lock().unwrap().is_empty(),
            "routine Esc while idle must NOT publish emergency stop"
        );
        let _ = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect("cached idle driver must still serve list_apps after ignored Esc");
        assert_eq!(
            engine.inner.lock().await.generation,
            gen_before,
            "ignored idle Esc must NOT kill or restart the cached idle driver"
        );

        // Remove the idle trigger before bind_app restarts the driver with an expanded manifest,
        // so the restarted helper does not replay the old idle trigger while bind_app is in-flight.
        std::fs::remove_file(&idle_trigger).unwrap();
        std::fs::remove_file(&helper_ready).unwrap();

        // Now perform a real input so active_until covers the active lease window.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        let _ = engine
            .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
            .await
            .expect("press_key activates lease window");

        let ready2_start = std::time::Instant::now();
        while !helper_ready.exists() {
            assert!(
                ready2_start.elapsed() < Duration::from_secs(10),
                "restarted fake helper watcher never started"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }

        // Trigger Esc while within active_until -> must immediately enter emergency stop.
        std::fs::write(&active_trigger, "go\n").unwrap();
        let stop_wait = std::time::Instant::now();
        while !engine.is_emergency_stopped() {
            assert!(
                stop_wait.elapsed() < Duration::from_secs(5),
                "fd 3 personStop within active lease window did not trigger emergency stop"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let seen = observed_states.lock().unwrap().clone();
        assert!(
            seen.iter()
                .any(|s| s.emergency_stopped
                    && s.reason.as_deref() == Some(EMERGENCY_STOP_ESC_REASON)),
            "observer must receive emergency stop when active: {seen:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cursor_sync_retries_when_enabled_call_fails_transiently() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let failed_once = dir.path().join("enabled-failed-once");
        let extra = format!(
            r#"
        if name == "set_agent_cursor_enabled" and not os.path.exists({failed_once:?}):
            with open({failed_once:?}, "w") as ff:
                ff.write("1\n")
                ff.flush()
            send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"code": "transient"}}, "try again")}})
            handled = True
"#,
            failed_once = failed_once.display().to_string(),
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-retry-enabled", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        // First call: set_agent_cursor_enabled fails transiently -> cursor_synced stays None.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
        )
        .await
        .expect("first list_apps");
        assert!(
            engine.inner.lock().await.cursor_synced.is_none(),
            "cursor_synced must not be cached when enabled_ok is false"
        );

        // Second call retries sync; set_agent_cursor_enabled succeeds -> cursor_synced is cached.
        let _ = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect("second list_apps");
        assert!(engine.inner.lock().await.cursor_synced.is_some());

        // Third call reuses the cached sync without calling set_agent_cursor_enabled again.
        let _ = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect("third list_apps");

        let enabled_calls = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|e| e["tool"].as_str() == Some("set_agent_cursor_enabled"))
            .count();
        assert_eq!(enabled_calls, 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn driver_drop_during_badge_refresh_returns_driver_unavailable_without_panic() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let crash_on_badge = dir.path().join("crash-badge");
        let extra = format!(
            r#"
        if name == "list_apps":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"apps": [
                {{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}},
                {{"pid": 43, "bundle_id": "com.apple.Notes", "name": "Notes"}}
            ]}})}})
            handled = True
        elif name == "list_windows":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"windows": [
                {{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}},
                {{"pid": 43, "window_id": 8, "title": "Note", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}
            ]}})}})
            handled = True
        elif name == "set_agent_cursor_theme" and os.path.exists({crash_on_badge:?}):
            sys.exit(1)
"#,
            crash_on_badge = crash_on_badge.display().to_string(),
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-badge-drop", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let bind_for = |thread: &str| {
            let mut c = ctx(None, None);
            c.thread = ThreadId::new(thread);
            c
        };
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx_from(bind_for("thread-a")),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind A");
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx_from(bind_for("thread-b")),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.Notes", "window_id": 8}),
            ),
        )
        .await
        .expect("bind B");

        // Thread A acquires a lease on TextEdit (active_bots == 1).
        let mut click_a = bound_ctx();
        click_a.thread = ThreadId::new("thread-a");
        let _ = engine
            .call(click_a, AppMethod::PressKey, json!({"key": "a"}))
            .await
            .expect("thread-a press_key");

        // Arm crash during the badge refresh triggered when thread-b bumps active_bots 1 -> 2.
        std::fs::write(&crash_on_badge, "crash\n").unwrap();
        let mut click_b = ctx(
            Some(crate::screen::app_port::AppBinding {
                pid: 43,
                window_id: 8,
            }),
            Some(json!({"id": "app-b", "kind": "app", "generation": 1})),
        );
        click_b.thread = ThreadId::new("thread-b");
        let err = engine
            .call(click_b, AppMethod::PressKey, json!({"key": "b"}))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "driver_unavailable");
        assert_eq!(err.effect(), Effect::NotSent);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cua_actions_emit_cursor_phases_points_and_clear_on_end_and_stop() {
        use crate::cursor::CursorPhaseEvent;
        use goat2_contracts::AgentCursorPhase;

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}
            ]})})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                {"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 800, "height": 600}}
            ]})})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-cursor-phases", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let events: Arc<std::sync::Mutex<Vec<CursorPhaseEvent>>> = Arc::default();
        let sink = events.clone();
        let phases = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
        engine.set_cursor_phases(phases);

        // Bind the window first.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        // Trigger a type_text and press_key on the bound window.
        let _ = engine
            .call(bound_ctx(), AppMethod::TypeText, json!({"text": "hi"}))
            .await
            .expect("type_text");
        let _ = engine
            .call(bound_ctx(), AppMethod::PressKey, json!({"key": "Enter"}))
            .await
            .expect("press_key");

        // Trigger an invalid invoke_menu error -> guard must settle back to Resting, never stay Thinking.
        let err = engine
            .call(bound_ctx(), AppMethod::InvokeMenu, json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "invalid_argument");

        let recorded = events.lock().unwrap().clone();
        let phases_seen: Vec<_> = recorded.iter().map(|e| e.snapshot.phase.clone()).collect();
        assert!(
            phases_seen.contains(&AgentCursorPhase::Thinking),
            "{phases_seen:?}"
        );
        assert!(
            phases_seen.contains(&AgentCursorPhase::Acting),
            "{phases_seen:?}"
        );
        assert_eq!(
            recorded.last().map(|e| &e.snapshot.phase),
            Some(&AgentCursorPhase::Resting),
            "error path must settle back to Resting"
        );

        // EndForeground hides the cursor for the target.
        let _ = engine
            .call(bound_ctx(), AppMethod::EndForeground, json!({}))
            .await
            .expect("end_foreground");
        assert_eq!(
            events.lock().unwrap().last().map(|e| &e.snapshot.phase),
            Some(&AgentCursorPhase::Hidden)
        );

        // Start a fresh turn target and verify emergency_stop_all hides its cursor immediately.
        let mut turn2 = bound_ctx();
        turn2.turn_id = "turn-2".into();
        let _ = engine
            .call(turn2, AppMethod::PressKey, json!({"key": "a"}))
            .await
            .expect("turn 2 press_key");
        assert_eq!(
            events.lock().unwrap().last().map(|e| &e.snapshot.phase),
            Some(&AgentCursorPhase::Resting)
        );
        let _ = engine.emergency_stop_all("user pressed Esc").await;
        assert_eq!(
            events.lock().unwrap().last().map(|e| &e.snapshot.phase),
            Some(&AgentCursorPhase::Hidden)
        );
    }

    #[test]
    fn cua_action_points_normalizes_window_element_and_drag_coordinates() {
        let mut bound = BoundWindow::new(
            json!({"id": "app-1", "kind": "app", "generation": 1}),
            42,
            7,
            "com.apple.TextEdit".into(),
        );
        bound.window_bounds = Some(super::super::desktop::frames::Rect {
            x: 100.0,
            y: 200.0,
            w: 1000.0,
            h: 500.0,
        });
        let mut frames = super::super::desktop::frames::ElementFrames::default();
        frames.insert(
            "el_1".into(),
            super::super::desktop::frames::Placed {
                frame: super::super::desktop::frames::Rect {
                    x: 300.0,
                    y: 300.0,
                    w: 100.0,
                    h: 50.0,
                },
                window: bound.window_bounds,
            },
        );
        bound.frames = Some(frames);

        // Window point (250, 125) on 1000x500 -> (0.25, 0.25), acting = true.
        let click_pts = cua_action_points(
            "click",
            &Map::new(),
            Some((250.0, 125.0)),
            Some(&bound),
            None,
        );
        assert_eq!(click_pts.len(), 1);
        assert!(click_pts[0].1);
        assert!((click_pts[0].0.fx - 0.25).abs() < 1e-6);
        assert!((click_pts[0].0.fy - 0.25).abs() < 1e-6);

        // Element token center: (300 + 50 - 100)/1000 = 0.25, (300 + 25 - 200)/500 = 0.25.
        let mut el_args = Map::new();
        el_args.insert("element_token".into(), json!("el_1"));
        let el_pts = cua_action_points("click", &el_args, None, Some(&bound), None);
        assert_eq!(el_pts.len(), 1);
        assert!((el_pts[0].0.fx - 0.25).abs() < 1e-6);
        assert!((el_pts[0].0.fy - 0.25).abs() < 1e-6);

        // Drag emits Moving at `from` and Acting at `to`.
        let mut drag_args = Map::new();
        drag_args.insert("from_point".into(), json!([100.0, 100.0]));
        drag_args.insert("to_point".into(), json!([500.0, 250.0]));
        let drag_pts = cua_action_points("drag", &drag_args, None, Some(&bound), None);
        assert_eq!(drag_pts.len(), 2);
        assert!(!drag_pts[0].1);
        assert!((drag_pts[0].0.fx - 0.1).abs() < 1e-6 && (drag_pts[0].0.fy - 0.2).abs() < 1e-6);
        assert!(drag_pts[1].1);
        assert!((drag_pts[1].0.fx - 0.5).abs() < 1e-6 && (drag_pts[1].0.fy - 0.5).abs() < 1e-6);

        // move_cursor emits Moving (acting = false).
        let move_pts = cua_action_points(
            "move_cursor",
            &Map::new(),
            Some((500.0, 250.0)),
            Some(&bound),
            None,
        );
        assert_eq!(move_pts.len(), 1);
        assert!(!move_pts[0].1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn desktop_cua_actions_emit_cursor_phases_points_and_hub_snapshots() {
        use goat2_contracts::AgentCursorPhase;

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}
            ]})})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                {"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 100, "y": 50, "width": 400, "height": 200}}
            ]})})
            handled = True
        elif name == "get_window_state":
            if args.get("include_screenshot"):
                png_1x1 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
                send({"jsonrpc": "2.0", "id": req_id, "result": {
                    "isError": False,
                    "content": [
                        {"type": "text", "text": "window"},
                        {"type": "image", "mimeType": "image/png", "data": png_1x1}
                    ],
                    "structuredContent": {
                        "pid": 42,
                        "window_id": 7,
                        "window_title": "Doc",
                        "snapshot_id": "snap-1",
                        "window_bounds": {"x": 100, "y": 50, "width": 400, "height": 200},
                        "screenshot_width": 1,
                        "screenshot_height": 1,
                        "screenshot_scale": 1.0,
                        "capture_id": "cap-1"
                    }
                }})
            else:
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-1",
                    "window_bounds": {"x": 100, "y": 50, "width": 400, "height": 200},
                    "tree_markdown": "- [0] AXWindow \"Doc\"\n  - [1] AXButton \"Save\"",
                    "elements_complete": True,
                    "elements": [
                        {"element_index": 0, "element_token": "tok-win", "role": "AXWindow", "label": "Doc", "frame": {"x": 100, "y": 50, "w": 400, "h": 200}},
                        {"element_index": 1, "parent_index": 0, "element_token": "tok-save", "role": "AXButton", "label": "Save", "actions": ["AXPress"], "frame": {"x": 180, "y": 90, "w": 40, "h": 20}}
                    ]
                })})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-cursor-phases-hub", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);

        let hub = crate::cursor::CursorHub::new();
        let flusher = tokio::spawn(hub.clone().run());
        let (_, mut hub_rx) = hub.subscribe(&ThreadId::new("thread-1"));
        let recorded = Arc::new(std::sync::Mutex::new(
            Vec::<crate::cursor::CursorPhaseEvent>::new(),
        ));
        let rec_sink = recorded.clone();
        let hub_sink = hub.clone();
        let phases = ScreenCursorPhases::new(move |event| {
            rec_sink.lock().unwrap().push(event.clone());
            if !event.overlay_only {
                hub_sink.publish(event.thread_id, event.snapshot);
            }
        });

        let engine = CuaAppEngine::new(Some(launch), None, desk).with_cursor_phases(phases);

        let make_ctx = |call_id: u64, binding, target_ref| AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: ThreadId::new("thread-1"),
            run_id: RunId::new("run-1"),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id,
            binding,
            target_ref,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        };
        let app_binding = Some(AppBinding {
            pid: 42,
            window_id: 7,
        });
        let app_ref = Some(json!({
            "kind": "app",
            "environmentId": "thread-1",
            "runId": "run-1",
            "turnId": "turn-1",
            "id": "target-1",
            "generation": 1
        }));

        // 1. Bind the window.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx_from(make_ctx(1, None, None)),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");

        // 2. Observe populates element frames and emits Thinking -> Resting.
        let obs = engine
            .call(
                make_ctx(2, app_binding, app_ref.clone()),
                AppMethod::GetAccessibilityTree,
                json!({}),
            )
            .await
            .expect("observe");
        let save_ref = obs.value["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "Save")
            .unwrap()["ref"]
            .clone();

        // 3. Click on the observed Save button emits Thinking -> Acting(0.25, 0.25) -> Resting.
        let _ = engine
            .call(
                make_ctx(3, app_binding, app_ref.clone()),
                AppMethod::Click,
                json!({"elementRef": save_ref}),
            )
            .await
            .expect("click Save");

        // 4. Screenshot hides the cursor with Capture reason.
        let _ = engine
            .call(
                make_ctx(4, app_binding, app_ref.clone()),
                AppMethod::Screenshot,
                json!({}),
            )
            .await
            .expect("screenshot");

        // 5. Subsequent TypeText after Screenshot resumes on a higher generation.
        let _ = engine
            .call(
                make_ctx(5, app_binding, app_ref.clone()),
                AppMethod::TypeText,
                json!({"text": "hello"}),
            )
            .await
            .expect("type_text");

        // 6. EndForeground hides the cursor with Ended reason.
        let _ = engine
            .call(
                make_ctx(6, app_binding, app_ref),
                AppMethod::EndForeground,
                json!({}),
            )
            .await
            .expect("end_foreground");

        let events = recorded.lock().unwrap().clone();
        let summary: Vec<(u64, AgentCursorPhase, Option<CursorHideReason>)> = events
            .iter()
            .map(|e| {
                (
                    e.snapshot.identity.generation,
                    e.snapshot.phase.clone(),
                    e.hide_reason,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (1, AgentCursorPhase::Thinking, None),
                (1, AgentCursorPhase::Resting, None),
                (1, AgentCursorPhase::Thinking, None),
                (1, AgentCursorPhase::Acting, None),
                (1, AgentCursorPhase::Resting, None),
                (1, AgentCursorPhase::Hidden, Some(CursorHideReason::Capture)),
                (2, AgentCursorPhase::Thinking, None),
                (2, AgentCursorPhase::Acting, None),
                (2, AgentCursorPhase::Resting, None),
                (2, AgentCursorPhase::Hidden, Some(CursorHideReason::Ended)),
            ],
            "unexpected cursor phase sequence: {summary:?}"
        );
        // Verify the Acting event carried the exact normalized Save button center (0.25, 0.25).
        assert_eq!(
            events[3].snapshot.point,
            Some(AgentCursorPoint { fx: 0.25, fy: 0.25 })
        );

        // Verify CursorHub fanned out live frames to thread subscribers and cleared replay on end.
        let mut received = Vec::new();
        while let Ok(Some(frame)) =
            tokio::time::timeout(Duration::from_millis(120), hub_rx.recv()).await
        {
            received.push(frame);
        }
        assert!(
            !received.is_empty(),
            "CursorHub subscriber must receive snapshots"
        );
        assert_eq!(received.last().unwrap().phase, AgentCursorPhase::Hidden);
        let (replay, _) = hub.subscribe(&ThreadId::new("thread-1"));
        assert!(replay.is_empty(), "ended target leaves no stale replay");
        flusher.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn desktop_cua_cursor_phases_handle_emergency_stop_pause_and_approval_wait() {
        use goat2_contracts::AgentCursorPhase;

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"},
                {"pid": 43, "bundle_id": "com.apple.Notes", "name": "Notes"}
            ]})})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                {"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 200}},
                {"pid": 43, "window_id": 8, "title": "Note", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 200}}
            ]})})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-cursor-lifecycle", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);

        let recorded = Arc::new(std::sync::Mutex::new(
            Vec::<crate::cursor::CursorPhaseEvent>::new(),
        ));
        let sink = recorded.clone();
        let phases = ScreenCursorPhases::new(move |event| {
            sink.lock().unwrap().push(event);
        });
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
        engine.set_cursor_phases(phases);

        let make_ctx = |call_id: u64, binding, target_ref| AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: ThreadId::new("thread-1"),
            run_id: RunId::new("run-1"),
            turn_id: "turn-1".into(),
            cell_id: "cell-1".into(),
            call_id,
            binding,
            target_ref,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        };
        let app_binding = Some(AppBinding {
            pid: 42,
            window_id: 7,
        });
        let app_ref = Some(json!({
            "kind": "app",
            "environmentId": "thread-1",
            "runId": "run-1",
            "turnId": "turn-1",
            "id": "target-1",
            "generation": 1
        }));

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx_from(make_ctx(1, None, None)),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        let _ = engine
            .call(
                make_ctx(2, app_binding, app_ref.clone()),
                AppMethod::PressKey,
                json!({"key": "a"}),
            )
            .await
            .expect("press_key");

        // 1. Emergency stop hides cursor immediately and allows resumable recovery after resume.
        let _ = engine.emergency_stop_esc().await;
        assert!(engine.resume_from_emergency_stop());

        // 2. Next input resumes on generation 2.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx_from(make_ctx(3, app_binding, app_ref.clone())),
                AppMethod::PressKey,
                json!({"key": "b"}),
            ),
        )
        .await
        .expect("press_key after resume");

        // 3. Human-input pause followed by an input hides cursor with HumanInput.
        let now = now_ms();
        engine.pause().human_input(now, &[(now, None)]);
        let err = engine
            .call(
                make_ctx(4, app_binding, app_ref.clone()),
                AppMethod::PressKey,
                json!({"key": "c"}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "screen_paused");

        // 4. Person resumes -> next input resumes on generation 3.
        desk.resumed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = engine
            .call(
                make_ctx(5, app_binding, app_ref.clone()),
                AppMethod::PressKey,
                json!({"key": "d"}),
            )
            .await
            .expect("press_key after human resume");

        // 5. Approval wait on another app in the same thread hides cursor with Idle.
        *desk.answer.lock().unwrap() = None;
        let err = engine
            .call(
                make_ctx(6, None, None),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.Notes", "window_id": 8}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "app_needs_approval");

        let summary: Vec<(u64, AgentCursorPhase, Option<CursorHideReason>)> = recorded
            .lock()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e.snapshot.identity.generation,
                    e.snapshot.phase.clone(),
                    e.hide_reason,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                (1, AgentCursorPhase::Thinking, None),
                (1, AgentCursorPhase::Acting, None),
                (1, AgentCursorPhase::Resting, None),
                (1, AgentCursorPhase::Hidden, Some(CursorHideReason::Ended)),
                (2, AgentCursorPhase::Thinking, None),
                (2, AgentCursorPhase::Acting, None),
                (2, AgentCursorPhase::Resting, None),
                (
                    2,
                    AgentCursorPhase::Hidden,
                    Some(CursorHideReason::HumanInput)
                ),
                (3, AgentCursorPhase::Thinking, None),
                (3, AgentCursorPhase::Acting, None),
                (3, AgentCursorPhase::Resting, None),
                (3, AgentCursorPhase::Hidden, Some(CursorHideReason::Idle)),
            ],
            "unexpected lifecycle cursor sequence: {summary:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn overlay_show_fires_on_bind_observe_screenshot_restore_and_input_with_cursor_sync() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let overlay_dir = dir.path().join("overlays");
        std::fs::create_dir_all(&overlay_dir).unwrap();
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
        let extra = format!(
            r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    per_pid_log = os.path.join({overlay_dir:?}, f"overlay-{{os.getpid()}}.jsonl")
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open(per_pid_log, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name == "get_window_state":
            structured = {{
                "pid": 42,
                "window_id": 7,
                "window_title": "Doc",
                "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                "screenshot_width": 1,
                "screenshot_height": 1,
                "tree_markdown": "- [0] AXWindow \"Doc\"",
                "elements_complete": True,
                "snapshot_id": "snap-1",
                "elements": [
                    {{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}
                ],
            }}
            content = [
                {{"type": "text", "text": "window"}},
                {{"type": "image", "mimeType": "image/png", "data": "{png_b64}"}},
            ]
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result(structured, content)}})
            handled = True
"#,
            overlay_dir = overlay_dir.display().to_string(),
            png_b64 = png_b64,
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-overlay", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        // 1. bind_app -> starts driver, syncs cursor, and shows overlay with statusText.
        let bound_reply = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        assert_eq!(bound_reply.value["binding"]["windowId"], json!(7));

        // 2. get_window_state -> keeps overlay shown.
        let _ = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("get_window_state");

        // 3. screenshot -> hides overlay + cursor during capture, then restores BOTH after capture.
        let shot = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot");

        // 4. click -> shows overlay with acting phase + action statusText.
        let element_ref = shot.value["elements"][0]["ref"].clone();
        let _ = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": element_ref}),
            )
            .await
            .expect("click");

        // 5. While CUA is paused, observe is refused at once and keeps the overlay hidden.
        engine.pause().human_input(
            now_ms(),
            &[(now_ms(), Some(super::super::input_log::InputKind::Keyboard))],
        );
        let paused = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect_err("get_window_state while paused is refused");
        assert_eq!(paused.code(), "screen_paused");
        assert!(paused.nothing_sent());

        // Wait boundedly for the active helper process's dedicated fd 3 log to flush all 6 commands
        // (isolated per helper PID so an earlier driver restart's shutdown `hide` cannot race).
        let overlay_cmds = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                    for entry in entries.flatten() {
                        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                            continue;
                        };
                        let parsed: Vec<Value> = raw
                            .lines()
                            .filter_map(|l| serde_json::from_str(l).ok())
                            .collect();
                        let has_click_acting = parsed.iter().any(|e| {
                            e["command"]["op"] == "show" && e["command"]["phase"] == "acting"
                        });
                        // bind(show) + observe(show) + screenshot(hide + show) + click(acting + resting) + paused-observe(hide) = 7
                        if has_click_acting && parsed.len() >= 7 {
                            return parsed;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("overlay commands logged over fd 3");

        let ops: Vec<(&str, Option<&str>, Option<&str>)> = overlay_cmds
            .iter()
            .map(|entry| {
                let cmd = &entry["command"];
                (
                    cmd["op"].as_str().unwrap_or(""),
                    cmd["phase"].as_str(),
                    cmd["statusText"].as_str(),
                )
            })
            .collect();
        assert_eq!(ops[0].0, "show", "bind_app must show overlay: {ops:?}");
        assert_eq!(
            ops[1].0, "show",
            "get_window_state must show overlay: {ops:?}"
        );
        assert_eq!(
            ops[2].0, "hide",
            "screenshot must hide overlay before capture: {ops:?}"
        );
        assert_eq!(
            ops[3].0, "show",
            "screenshot must restore overlay after capture: {ops:?}"
        );
        assert_eq!(ops[4].0, "show", "click must show overlay: {ops:?}");
        assert_eq!(
            ops[4].1,
            Some("acting"),
            "click overlay phase must be acting: {ops:?}"
        );
        assert_eq!(
            ops[5].0, "show",
            "click completion must transition overlay to resting: {ops:?}"
        );
        assert_eq!(
            ops[5].1,
            Some("resting"),
            "click completion phase must be resting: {ops:?}"
        );
        assert_eq!(
            ops[6].0, "hide",
            "observe while paused must keep overlay hidden: {ops:?}"
        );

        for entry in overlay_cmds.iter().filter(|e| e["command"]["op"] == "show") {
            let cmd = &entry["command"];
            assert_eq!(cmd["windowId"], json!(7));
            assert_eq!(cmd["pid"], json!(42));
            assert_eq!(cmd["showBorder"], json!(true));
            assert_eq!(cmd["escEnabled"], json!(true));
            let status = cmd["statusText"].as_str().unwrap_or("");
            assert!(!status.is_empty(), "statusText must be non-empty: {cmd}");
            assert!(
                status.contains("TextEdit"),
                "statusText must name the controlled app: {status}"
            );
            assert!(
                !status.contains("Esc to stop"),
                "Rust host must leave the Esc/Stop-in-GOAT hint to Overlay.swift's escapeAvailable check: {status}"
            );
        }

        // Verify cursor setup + screenshot hide/restore sequence on MCP wire.
        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(logged.iter().any(|e| e["tool"] == "set_agent_cursor_theme"));
        assert!(
            logged
                .iter()
                .any(|e| e["tool"] == "set_agent_cursor_motion")
        );
        assert!(logged.iter().any(|e| e["tool"] == "set_agent_cursor_badge"));
        let enabled_seq: Vec<bool> = logged
            .iter()
            .filter(|e| e["tool"] == "set_agent_cursor_enabled")
            .filter_map(|e| e["args"]["enabled"].as_bool())
            .collect();
        assert!(
            !enabled_seq.is_empty() && enabled_seq.iter().all(|enabled| !enabled),
            "helper-owned cursor must never enable the driver overlay: {enabled_seq:?}"
        );
    }

    /// Merge point (N5 x L3b): N5 gates every helper show (phase events, settings redraws,
    /// direct shows, post-input resting) on current_overlay_suppression; L3b's fail-closed
    /// conditions must be part of it, or a cursor event would redraw a redacted overlay.
    #[test]
    fn l3b_privacy_conditions_suppress_every_n5_overlay_show() {
        use std::sync::atomic::Ordering;
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        assert_eq!(engine.current_overlay_suppression(), None);
        assert!(
            engine
                .build_overlay_show_command(7, 42, "app", "thinking", None)
                .is_some()
        );
        engine.capture_cancel_dirty.store(true, Ordering::SeqCst);
        assert_eq!(
            engine.current_overlay_suppression(),
            Some(OverlaySuppression::CaptureCancelled)
        );
        assert!(
            engine
                .build_overlay_show_command(7, 42, "app", "thinking", None)
                .is_none()
        );
        engine.capture_cancel_dirty.store(false, Ordering::SeqCst);
        engine.unconfirmed_stop_fenced.store(true, Ordering::SeqCst);
        assert_eq!(
            engine.current_overlay_suppression(),
            Some(OverlaySuppression::StopUnconfirmed)
        );
        engine
            .unconfirmed_stop_fenced
            .store(false, Ordering::SeqCst);
        engine.secure_input_override.store(true, Ordering::Release);
        assert_eq!(
            engine.current_overlay_suppression(),
            Some(OverlaySuppression::SecureInput)
        );
        assert_eq!(
            OverlaySuppression::SecureInput.hide_reason(),
            "secure_input"
        );
        assert!(
            engine
                .build_overlay_show_command(7, 42, "app", "thinking", None)
                .is_none()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn capture_cancellation_and_privacy_refusal_never_resurrect_overlay() {
        for (mode, stop_owner) in [
            ("success", false),
            ("error", false),
            ("success", true),
            ("error", true),
            ("cancel_capture", false),
            ("cancel_capture", true),
            ("cancel_hide", false),
            ("cancel_hide", true),
            ("hide_fail", false),
            ("hide_fail", true),
            ("secure_input_mid_capture", false),
            ("private_browsing_title", false),
            ("pause", false),
            ("pause_resume", false),
            ("emergency_resume", false),
            ("emergency", false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("calls.jsonl");
            let overlay = dir.path().join("overlay.jsonl");
            let entered = dir.path().join("entered");
            let release = dir.path().join("release");
            let hide_entered = dir.path().join("hide-entered");
            let window_title = if mode == "private_browsing_title" {
                "Account — Private Browsing"
            } else {
                "Doc"
            };
            let extra = format!(
                r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    ov_fd = overlay_fd()
                    seen_before = False
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for line in ov:
                            with open({overlay:?}, "a") as f:
                                f.write(line); f.flush()
                            item = json.loads(line)
                            op = item.get("command", {{}}).get("op")
                            if op == "before_capture":
                                seen_before = True
                            if item.get("seq"):
                                if seen_before and op == "hide":
                                    open({hide_entered:?}, "w").close()
                                    if {cancel_hide}: continue
                                    if {hide_fail}:
                                        while not os.path.exists({release:?}): time.sleep(0.01)
                                        os.write(ov_fd, (json.dumps({{"ack": item["seq"], "ok": False}}) + "\n").encode())
                                        continue
                                os.write(ov_fd, (json.dumps({{"ack": item["seq"], "ok": True}}) + "\n").encode())
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name == "get_window_state":
            open({entered:?}, "w").close()
            while not os.path.exists({release:?}): time.sleep(0.01)
            if {fail}:
                result = err_result({{"status": "refused", "message": "fake capture failure"}})
            else:
                result = ok_result({{"pid": 42, "window_id": 8, "window_title": {window_title:?}, "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}}, "screenshot_width": 1, "screenshot_height": 1, "tree_markdown": "", "elements_complete": True, "snapshot_id": "snap-1", "elements": []}}, [{{"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="}}])
            send({{"jsonrpc": "2.0", "id": req_id, "result": result}})
            handled = True
"#,
                overlay = overlay.display().to_string(),
                entered = entered.display().to_string(),
                release = release.display().to_string(),
                hide_entered = hide_entered.display().to_string(),
                window_title = window_title,
                cancel_hide = if mode == "cancel_hide" {
                    "True"
                } else {
                    "False"
                },
                hide_fail = if mode == "hide_fail" { "True" } else { "False" },
                fail = if mode == "error" { "True" } else { "False" }
            );
            let bundle_id = "si.goat.goat2.dev.computer-use";
            let script = fake_mcp_driver_script(
                super::super::pin::DRIVER_VERSION,
                Some(bundle_id),
                &log,
                &extra,
            );
            let exe = write_fake_mcp_executable(dir.path(), "fake-helper-owner", &script);
            let helper = super::super::driver::HelperApp {
                app: dir.path().join("FakeHelper.app"),
                executable: exe,
                bundle_id: bundle_id.to_owned(),
                source: super::super::helper::HelperSource::Bundled,
            };
            let desk = Arc::new(Desk::default());
            *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
            let engine = Arc::new(CuaAppEngine::new(
                Some(DriverLaunch::through(helper, dir.path().join("cua"))),
                None,
                desk,
            ));
            wait_fake_driver_startup(
                &log,
                engine.call(
                    startup_ctx(),
                    AppMethod::BindApp,
                    json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
                ),
            )
            .await
            .unwrap();
            let owner = bound_ctx().thread;
            let mut capture_ctx = bound_ctx();
            capture_ctx.thread = ThreadId::new("thread-b");
            capture_ctx.binding.as_mut().unwrap().window_id = 8;
            {
                let mut inner = engine.inner.lock().await;
                let mut other_bound = BoundWindow::new(
                    capture_ctx.target_ref.clone().unwrap(),
                    42,
                    8,
                    "com.apple.TextEdit".into(),
                );
                other_bound.bundle_id = Some("com.apple.TextEdit".into());
                other_bound.connection_generation = inner.generation;
                inner
                    .bound
                    .insert(CuaAppEngine::bound_key(&capture_ctx).unwrap(), other_bound);
            }
            // The owner's overlay (window 7) is the one a capture may restore.
            let owner_point = AgentCursorPoint { fx: 0.25, fy: 0.5 };
            {
                let config = engine.cursor_config();
                let mut bridge = engine.overlay_bridge.lock().unwrap();
                bridge.show_direct(
                    Some(&owner),
                    None,
                    OverlayTargetBinding {
                        window_id: 7,
                        pid: 42,
                        app: "com.apple.TextEdit".into(),
                        cursor_label: "TextEdit".into(),
                    },
                    AgentCursorPhase::Resting,
                    Some(owner_point),
                    None,
                    &config,
                );
            }
            AppEngine::clear_thread_cursors(&*engine, "other-thread");
            assert_eq!(
                engine
                    .overlay_bridge
                    .lock()
                    .unwrap()
                    .active_point_for(&owner, "window:7"),
                Some(owner_point)
            );
            // Acknowledged barrier separates setup/BindApp overlay commands from the capture under test.
            {
                let inner = engine.inner.lock().await;
                let driver = inner.driver.as_ref().unwrap();
                assert!(matches!(
                    driver
                        .send_overlay_and_wait(
                            json!({"op": "before_capture"}),
                            Duration::from_secs(5),
                        )
                        .await,
                    OverlayHideOutcome::Confirmed
                ));
            }
            let task_engine = engine.clone();
            let task = tokio::spawn(async move {
                task_engine
                    .call(
                        startup_ctx_from(capture_ctx),
                        AppMethod::Screenshot,
                        json!({}),
                    )
                    .await
            });
            tokio::time::timeout(Duration::from_secs(10), async {
                while !(if mode == "cancel_hide" || mode == "hide_fail" {
                    hide_entered.exists()
                } else {
                    entered.exists()
                }) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            if stop_owner {
                AppEngine::clear_thread_cursors(&*engine, owner.as_str());
                assert!(
                    engine
                        .overlay_bridge
                        .lock()
                        .unwrap()
                        .active_point_for(&owner, "window:7")
                        .is_none()
                );
            }
            if mode == "secure_input_mid_capture" {
                engine
                    .secure_input_override
                    .store(true, std::sync::atomic::Ordering::Release);
                // Give SecureWatch (5ms poll) a chance to sample before releasing capture.
                tokio::time::sleep(Duration::from_millis(20)).await;
            } else if mode == "pause" || mode == "pause_resume" {
                let now = now_ms();
                engine.pause().human_input(now, &[(now, None)]);
                if mode == "pause_resume" {
                    engine.pause().resume(now + 1);
                }
            } else if mode == "emergency" || mode == "emergency_resume" {
                engine.pause().emergency_stop(now_ms(), "test");
                if mode == "emergency_resume" {
                    engine.pause().resume_from_emergency_stop(now_ms());
                }
            }
            if mode.starts_with("cancel_") {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            } else {
                std::fs::write(&release, "go").unwrap();
                let result = task.await.unwrap();
                let expect_err = matches!(
                    mode,
                    "error" | "hide_fail" | "secure_input_mid_capture" | "private_browsing_title"
                );
                assert_eq!(result.is_err(), expect_err, "mode={mode} result={result:?}");
                if matches!(mode, "secure_input_mid_capture" | "private_browsing_title") {
                    assert_eq!(result.unwrap_err().code(), "secure_input_active");
                }
            }
            // Acknowledged FIFO barrier proves all commands sent by the completed/cancelled call were read.
            {
                let inner = engine.inner.lock().await;
                let driver = inner.driver.as_ref().unwrap();
                assert!(matches!(
                    driver
                        .send_overlay_and_wait(json!({"op":"barrier"}), Duration::from_secs(5))
                        .await,
                    OverlayHideOutcome::Confirmed
                ));
            }
            let lines = std::fs::read_to_string(&overlay).unwrap();
            let cmds: Vec<Value> = lines
                .lines()
                .filter_map(|s| serde_json::from_str(s).ok())
                .collect();
            let before_idx = cmds
                .iter()
                .position(|v| v["command"]["op"] == "before_capture")
                .expect("before_capture barrier recorded");
            let capture_cmds = &cmds[before_idx + 1..];
            let hides: Vec<usize> = capture_cmds
                .iter()
                .enumerate()
                .filter_map(|(i, v)| (v["command"]["op"] == "hide").then_some(i))
                .collect();
            assert!(!hides.is_empty(), "{cmds:?}");
            let after_capture = &capture_cmds[hides[0] + 1..];
            if matches!(
                mode,
                "error"
                    | "cancel_capture"
                    | "cancel_hide"
                    | "hide_fail"
                    | "secure_input_mid_capture"
                    | "private_browsing_title"
                    | "pause"
                    | "pause_resume"
                    | "emergency"
                    | "emergency_resume"
            ) {
                assert!(
                    !after_capture.iter().any(|v| v["command"]["op"] == "show"),
                    "overlay resurrected in {mode} (stop_owner={stop_owner}): {cmds:?}"
                );
            } else if stop_owner {
                // The stopped owner's window never comes back; without a wired cursor hub the
                // capturing thread may still draw its own window (8).
                assert!(
                    !after_capture
                        .iter()
                        .any(|v| v["command"]["op"] == "show" && v["command"]["windowId"] == 7),
                    "stopped owner's overlay resurrected in {mode}: {cmds:?}"
                );
            } else {
                let restored = after_capture
                    .iter()
                    .find(|v| v["command"]["op"] == "show")
                    .expect("owner overlay restored");
                assert_eq!(restored["command"]["windowId"], json!(7));
                assert_eq!(restored["command"]["point"], json!({"fx":0.25,"fy":0.5}));
            }
            if matches!(mode, "cancel_capture" | "error") {
                let expected_reason = if mode == "cancel_capture" {
                    "capture_cancelled"
                } else {
                    "capture_error"
                };
                // While an unsettled cancelled/errored capture is pending, overlay show commands
                // remain redacted and an explicit suppression hide was pushed to the overlay channel.
                assert!(
                    after_capture.iter().any(|v| {
                        v["command"]["op"] == "hide" && v["command"]["reason"] == expected_reason
                    }),
                    "expected explicit {expected_reason} hide in {mode}: {cmds:?}"
                );
                assert!(
                    engine
                        .build_overlay_show_command(7, 42, "app", "thinking", None)
                        .is_none(),
                    "overlay must remain redacted after {mode} until driver resets"
                );
                // The next call must cleanly recycle the unsettled driver and restore normal operation.
                let gen_before = engine.inner.lock().await.generation;
                std::fs::write(&release, "go").unwrap();
                engine
                    .call(
                        startup_ctx(),
                        AppMethod::BindApp,
                        json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
                    )
                    .await
                    .expect("next call after unsettled capture recycles driver cleanly");
                let gen_after = engine.inner.lock().await.generation;
                assert!(
                    gen_after > gen_before,
                    "expected driver recycle after {mode} ({gen_before} -> {gen_after})"
                );
                assert!(
                    engine
                        .build_overlay_show_command(7, 42, "app", "thinking", None)
                        .is_some(),
                    "overlay must re-enable after unsettled driver cleanly restarts"
                );
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unconfirmed_stop_preserves_capture_cancel_dirty_and_fences_driver_until_exit() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("driver.log");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script =
            fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, Some(bundle_id), &log, "");
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-fence", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.path().join("cua"))),
            None,
            desk,
        );
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
            ),
        )
        .await
        .unwrap();
        let live_kill = engine
            .inner
            .lock()
            .await
            .driver
            .as_ref()
            .expect("driver running")
            .kill_handle();
        let gen_before = engine.inner.lock().await.generation;

        // Simulate a cancelled capture followed by an unconfirmed stop while the old child is alive.
        engine
            .capture_cancel_dirty
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let leaked_driver = {
            let mut inner = engine.inner.lock().await;
            let old = inner.driver.take().expect("driver taken");
            inner.unconfirmed_stops.push(live_kill);
            engine.mark_unconfirmed_stop_locked(&mut inner);
            old
        };
        assert!(engine.is_stop_fenced());
        assert!(
            engine
                .capture_cancel_dirty
                .load(std::sync::atomic::Ordering::Acquire)
        );
        assert!(
            engine
                .build_overlay_show_command(7, 42, "app", "thinking", None)
                .is_none(),
            "overlay must stay redacted while fenced"
        );

        // Subsequent no-driver cleanup must NOT clear capture_cancel_dirty or lift the fence.
        engine.record_driver_drop().await;
        assert!(engine.is_stop_fenced());
        assert!(
            engine
                .capture_cancel_dirty
                .load(std::sync::atomic::Ordering::Acquire),
            "no-driver cleanup must preserve capture_cancel_dirty while stop fence is active"
        );

        // Neither reads nor cursor sync nor restart may spawn a new driver while fenced.
        let fenced_read = engine
            .call(startup_ctx(), AppMethod::ListWindows, json!({}))
            .await
            .expect_err("fenced read must return driver_stop_unconfirmed");
        assert_eq!(fenced_read.code(), "driver_stop_unconfirmed");
        assert_eq!(engine.inner.lock().await.generation, gen_before);
        assert!(engine.inner.lock().await.driver.is_none());
        assert!(!engine.sync_cursor_if_running().await);

        // confirm_driver_recovery refuses to lift the fence while the unconfirmed process is alive,
        // and signals termination on the leaked process.
        engine.confirm_driver_recovery().await;
        assert!(
            engine.is_stop_fenced(),
            "recovery must not clear fence while old process is still alive"
        );

        // Once the leaked process exits positively, recovery lifts the fence and clears dirty.
        assert!(leaked_driver.shutdown().await);
        engine.confirm_driver_recovery().await;
        assert!(!engine.is_stop_fenced());
        assert!(
            !engine
                .capture_cancel_dirty
                .load(std::sync::atomic::Ordering::Acquire)
        );
        assert!(
            engine
                .build_overlay_show_command(7, 42, "app", "thinking", None)
                .is_some()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelling_driver_shutdown_keeps_fence_handle_and_capture_cancel_dirty() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("driver.log");
        let arm_hold = dir.path().join("arm_hold");
        let shutdown_entered = dir.path().join("shutdown_entered");
        let release = dir.path().join("release");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let extra = format!(
            r#"
        if not hasattr(log_event, "_eof_hook"):
            log_event._eof_hook = True
            import atexit, signal
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            def hold_exit():
                if not os.path.exists({arm_hold:?}):
                    return
                open({shutdown_entered:?}, "w").close()
                while not os.path.exists({release:?}):
                    time.sleep(0.01)
            atexit.register(hold_exit)
"#,
            arm_hold = arm_hold.display().to_string(),
            shutdown_entered = shutdown_entered.display().to_string(),
            release = release.display().to_string(),
        );
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-cancel-sd", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = Arc::new(CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.path().join("cua"))),
            None,
            desk,
        ));
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
            ),
        )
        .await
        .unwrap();
        let gen_before = engine.inner.lock().await.generation;
        std::fs::write(&arm_hold, "1").unwrap();
        engine
            .capture_cancel_dirty
            .store(true, std::sync::atomic::Ordering::SeqCst);

        // Trigger driver recycle and cancel it while `old.shutdown().await` is blocked on EOF.
        let recycle_engine = engine.clone();
        let recycle_task = tokio::spawn(async move {
            recycle_engine
                .call(
                    startup_ctx(),
                    AppMethod::BindApp,
                    json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while !shutdown_entered.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fake helper reached shutdown atexit hook");
        recycle_task.abort();
        assert!(recycle_task.await.unwrap_err().is_cancelled());

        // Durable fence + capture_cancel_dirty + retained kill handle must survive cancellation.
        assert!(engine.is_stop_fenced());
        assert!(
            engine
                .capture_cancel_dirty
                .load(std::sync::atomic::Ordering::Acquire)
        );
        assert!(
            engine
                .build_overlay_show_command(7, 42, "app", "thinking", None)
                .is_none()
        );
        let next_err = engine
            .call(startup_ctx(), AppMethod::ListWindows, json!({}))
            .await
            .expect_err("subsequent call after cancelled shutdown must stay fenced");
        assert_eq!(next_err.code(), "driver_stop_unconfirmed");
        assert_eq!(engine.inner.lock().await.generation, gen_before);
        assert!(engine.inner.lock().await.driver.is_none());

        // Release and wait for SIGKILL/reap to finish, then confirm recovery lifts the fence.
        std::fs::write(&release, "go").unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                engine.confirm_driver_recovery().await;
                if !engine.is_stop_fenced() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("recovery lifts fence once cancelled child positively exits");
        assert!(
            !engine
                .capture_cancel_dirty
                .load(std::sync::atomic::Ordering::Acquire)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cursor_sync_transport_loss_with_unconfirmed_stop_does_not_spawn_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("driver.log");
        let sync_hit = dir.path().join("sync_hit");
        let release = dir.path().join("release");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let extra = format!(
            r#"
        if not hasattr(log_event, "_sync_count"):
            log_event._sync_count = 0
            import signal
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
        if name == "set_agent_cursor_enabled":
            log_event._sync_count += 1
            if log_event._sync_count >= 2:
                open({sync_hit:?}, "w").close()
                # Drop MCP stdout so cursor sync sees transport_lost, while staying alive until release.
                os.close(1)
                while not os.path.exists({release:?}):
                    time.sleep(0.01)
                os._exit(0)
"#,
            sync_hit = sync_hit.display().to_string(),
            release = release.display().to_string(),
        );
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-sync-drop", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.path().join("cua"))),
            None,
            desk,
        );
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
            ),
        )
        .await
        .unwrap();
        let gen_before = engine.inner.lock().await.generation;

        // Mutate cursor config so the next call enters `driver()`'s reuse cursor-sync path, and
        // bound shutdown timeout so the lingering helper triggers an unconfirmed stop.
        *engine.shutdown_timeout_override.write().unwrap() = Some(Duration::from_millis(80));
        engine.cursor_config.write().unwrap().cursor_window_border = false;

        let mut list_ctx = startup_ctx();
        list_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let err = engine
            .call(list_ctx, AppMethod::ListWindows, json!({}))
            .await
            .expect_err("transport loss with unconfirmed stop must refuse instead of spawning");
        let log_text = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            sync_hit.exists(),
            "cursor sync path was exercised: {log_text}"
        );
        let (gen_now, has_driver, conn_lost) = {
            let inner = engine.inner.lock().await;
            (
                inner.generation,
                inner.driver.is_some(),
                inner.driver.as_ref().map(|d| d.is_connection_lost()),
            )
        };
        assert_eq!(
            err.code(),
            "driver_stop_unconfirmed",
            "fenced={} gen={gen_now} has_driver={has_driver} conn_lost={conn_lost:?} log={log_text}",
            engine.is_stop_fenced(),
        );
        assert!(engine.is_stop_fenced());
        assert_eq!(engine.inner.lock().await.generation, gen_before);
        assert!(engine.inner.lock().await.driver.is_none());

        std::fs::write(&release, "go").unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                engine.confirm_driver_recovery().await;
                if !engine.is_stop_fenced() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("recovery lifts fence once lingering child exits");
    }

    #[tokio::test]
    async fn full_access_honors_explicit_same_run_deny_and_refuses_unattended_non_person_runs() {
        // 1. Explicit same-run Deny beats FullAccess even on a person-started run.
        let desk = Arc::new(Desk::default());
        desk.full_access
            .store(true, std::sync::atomic::Ordering::SeqCst);
        *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
        let engine = CuaAppEngine::new(None, None, desk.clone());
        let err = engine
            .call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.TextEdit"}),
            )
            .await
            .expect_err("explicit same-run Deny must hold in FullAccess");
        assert_eq!(err.code(), "app_denied");
        assert!(err.nothing_sent());

        // Cached denial persists for the rest of the run even if desk.answer clears.
        *desk.answer.lock().unwrap() = None;
        let err_cached = engine
            .call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.TextEdit"}),
            )
            .await
            .expect_err("cached same-run Deny must persist in FullAccess");
        assert_eq!(err_cached.code(), "app_denied");

        // 2. Non-person-started run (bot/schedule/subagent) in FullAccess must NOT silently
        //    auto-admit; it must fall through to normal human approval.
        let bot_desk = Arc::new(Desk::default());
        bot_desk
            .full_access
            .store(true, std::sync::atomic::Ordering::SeqCst);
        bot_desk
            .not_person
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let bot_engine = CuaAppEngine::new(None, None, bot_desk.clone());
        let err_unattended = bot_engine
            .call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.TextEdit"}),
            )
            .await
            .expect_err("unattended FullAccess run must ask for approval");
        assert_eq!(err_unattended.code(), "app_needs_approval");
        assert!(err_unattended.nothing_sent());
        assert_eq!(
            *bot_desk.asked.lock().unwrap(),
            vec!["com.apple.TextEdit".to_owned()]
        );

        // Once explicitly approved in this run, the non-person run progresses past approval.
        *bot_desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let err_driver = bot_engine
            .call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.TextEdit"}),
            )
            .await
            .expect_err("no driver attached");
        assert_eq!(err_driver.code(), "computer_use_driver_missing");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn show_overlay_for_sends_hide_when_emergency_stopped_even_if_not_paused() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let overlay_dir = dir.path().join("overlays");
        std::fs::create_dir_all(&overlay_dir).unwrap();
        let extra = format!(
            r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    per_pid_log = os.path.join({overlay_dir:?}, f"overlay-{{os.getpid()}}.jsonl")
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open(per_pid_log, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
"#,
            overlay_dir = overlay_dir.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-estop-overlay", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        // Bind a window so a live driver with fd 3 overlay channel is running.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");

        // Trigger emergency stop WITHOUT setting human-input pause.
        engine
            .pause()
            .emergency_stop(now_ms(), "test emergency stop");
        assert!(engine.is_emergency_stopped());
        assert!(!engine.pause().is_paused());

        // show_overlay_for must send `hide` and NEVER `show` while emergency-stopped.
        {
            let inner = engine.inner.lock().await;
            let driver = inner.driver.as_ref().expect("driver still active");
            engine.show_overlay_for(driver, 7, 42, "com.apple.TextEdit", "acting", Some("click"));
        }

        let overlay_cmds = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                    for entry in entries.flatten() {
                        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                            continue;
                        };
                        let parsed: Vec<Value> = raw
                            .lines()
                            .filter_map(|l| serde_json::from_str(l).ok())
                            .collect();
                        // bind(show) + emergency-stopped show_overlay_for(hide) = 2
                        if parsed.len() >= 2 {
                            return parsed;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("overlay commands logged over fd 3");

        assert_eq!(overlay_cmds[0]["command"]["op"], json!("show"));
        assert_eq!(
            overlay_cmds[1]["command"]["op"],
            json!("hide"),
            "emergency-stopped engine must send hide instead of show: {overlay_cmds:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn screen_binding_cua_bind_by_mention_id_resolves_and_preserves_approval_gate() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("driver.log");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script =
            fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, Some(bundle_id), &log, "");
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-mention-bind", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        // Deny approval on first attempt to prove mentionId NEVER bypasses CUA approval!
        *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());

        let hints = crate::screen::ScreenBindingHints::from_context_records(&[
            goat2_contracts::ComposerContextRecord::Window {
                mention_id: "win_te".into(),
                app_bundle_id: "com.apple.TextEdit".into(),
                window_id: "7".into(),
                app_name: Some("TextEdit".into()),
                window_title: Some("Notes".into()),
            },
            goat2_contracts::ComposerContextRecord::App {
                mention_id: "app_te".into(),
                app_bundle_id: "com.apple.TextEdit".into(),
                name: Some("TextEdit".into()),
            },
        ]);
        let mut call_ctx = ctx(None, None);
        call_ctx.binding_hints = hints;

        // 1. Unknown mentionId is refused with unsupported (before approval/driver).
        let err = engine
            .call(
                call_ctx.clone(),
                AppMethod::BindApp,
                json!({"mentionId": "win_missing"}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "unsupported");
        assert!(err.nothing_sent());

        // 2. Mismatched bundleId fails closed with invalid_argument.
        let err = engine
            .call(
                call_ctx.clone(),
                AppMethod::BindApp,
                json!({"mentionId": "win_te", "bundleId": "com.evil.Other"}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "invalid_argument");
        assert!(err.nothing_sent());

        // 3. Mismatched windowId fails closed with invalid_argument.
        let err = engine
            .call(
                call_ctx.clone(),
                AppMethod::BindApp,
                json!({"mentionId": "win_te", "windowId": 999}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "invalid_argument");
        assert!(err.nothing_sent());

        // 4. Valid window mentionId still hits CUA approval gate (denied while desk returns Deny).
        let err = engine
            .call(
                call_ctx.clone(),
                AppMethod::BindApp,
                json!({"mentionId": "win_te"}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "app_denied");
        assert!(err.nothing_sent());

        // 5. On a new run where the person approves, valid window mentionId binds authoritative
        // bundle_id + window_id.
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        call_ctx.run_id = RunId::new("run-2");
        let bound = engine
            .call(
                call_ctx.clone(),
                AppMethod::BindApp,
                json!({"mentionId": "win_te"}),
            )
            .await
            .expect("approved window mentionId should bind");
        assert_eq!(bound.value["binding"]["windowId"], json!(7));

        // 6. Valid app mentionId + window_id also binds once approved, while mismatched bundleId fails.
        let err = engine
            .call(
                call_ctx.clone(),
                AppMethod::BindApp,
                json!({"mentionId": "app_te", "bundleId": "com.other.App", "window_id": 7}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "invalid_argument");

        let bound_app = engine
            .call(
                call_ctx,
                AppMethod::BindApp,
                json!({"mentionId": "app_te", "window_id": 7}),
            )
            .await
            .expect("approved app mentionId + window_id should bind");
        assert_eq!(bound_app.value["binding"]["windowId"], json!(7));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn screenshot_waits_for_overlay_hide_ack_before_get_window_state_and_does_not_hang_on_timeout()
     {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let events_log = dir.path().join("timing.jsonl");
        let ready_file = dir.path().join("ack.ready");
        let ack_mode = dir.path().join("ack.mode");
        std::fs::write(&ack_mode, "delay\n").unwrap();
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
        let extra = format!(
            r#"
        if not hasattr(log_event, "_ack_started"):
            log_event._ack_started = True
            import threading
            def watch_overlay_ack():
                try:
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        with open({ready_file:?}, "w") as rf:
                            rf.write("ready\n")
                            rf.flush()
                        fail_once_done = False
                        for ov_line in ov:
                            msg = json.loads(ov_line)
                            seq = msg.get("seq", 0)
                            cmd = msg.get("command", {{}})
                            if cmd.get("op") == "hide" and seq > 0:
                                mode = open({ack_mode:?}).read().strip()
                                if mode == "delay":
                                    time.sleep(0.02)
                                    with open({events_log:?}, "a") as ef:
                                        ef.write(json.dumps({{"event": "ack_sent", "seq": seq, "t": time.monotonic()}}) + "\n")
                                        ef.flush()
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                                elif mode == "negative":
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": False}}) + "\n").encode())
                                elif mode == "close":
                                    os.close(ov_fd)
                                    return
                                elif mode == "fail_once":
                                    if not fail_once_done:
                                        fail_once_done = True
                                        os.write(ov_fd, (json.dumps({{"ack": seq, "ok": False}}) + "\n").encode())
                                    else:
                                        with open({events_log:?}, "a") as ef:
                                            ef.write(json.dumps({{"event": "retry_ack_sent", "seq": seq, "t": time.monotonic()}}) + "\n")
                                            ef.flush()
                                        os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                except Exception:
                    pass
            threading.Thread(target=watch_overlay_ack, daemon=True).start()
        if name == "get_window_state":
            if args.get("include_screenshot"):
                with open({events_log:?}, "a") as ef:
                    ef.write(json.dumps({{"event": "get_window_state", "t": time.monotonic()}}) + "\n")
                    ef.flush()
            structured = {{
                "pid": 42,
                "window_id": 7,
                "window_title": "Doc",
                "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                "screenshot_width": 1,
                "screenshot_height": 1,
                "tree_markdown": "- [0] AXWindow \"Doc\"",
                "elements_complete": True,
                "snapshot_id": "snap-1",
                "elements": [
                    {{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}
                ],
            }}
            content = [
                {{"type": "text", "text": "window"}},
                {{"type": "image", "mimeType": "image/png", "data": "{png_b64}"}},
            ]
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result(structured, content)}})
            handled = True
"#,
            ready_file = ready_file.display().to_string(),
            ack_mode = ack_mode.display().to_string(),
            events_log = events_log.display().to_string(),
            png_b64 = png_b64,
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-ack-order", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);
        let events_seen = Arc::new(std::sync::Mutex::new(Vec::<
            goat2_host_screen::cursor::CursorPhaseEvent,
        >::new()));
        let sink = events_seen.clone();
        engine.set_cursor_phases(ScreenCursorPhases::new(move |event| {
            sink.lock().unwrap().push(event)
        }));

        // Generous ack timeout for the ordering sub-test so CPU load can never cause a spurious timeout.
        *engine.overlay_hide_ack_timeout.write().unwrap() = Duration::from_secs(2);

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        let wait_ready = std::time::Instant::now();
        while !ready_file.exists() {
            assert!(
                wait_ready.elapsed() < Duration::from_secs(10),
                "fd 3 ack watcher never became ready"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot with delayed ack");

        let events: Vec<Value> = std::fs::read_to_string(&events_log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let ack_idx = events
            .iter()
            .position(|e| e["event"] == "ack_sent")
            .expect("ack_sent recorded");
        let shot_idx = events
            .iter()
            .position(|e| e["event"] == "get_window_state")
            .expect("get_window_state recorded");
        assert!(
            ack_idx < shot_idx,
            "get_window_state must wait for overlay hide ack before capturing: {events:?}"
        );

        // 2. A negative ack (`ok: false`) triggers one retry before capturing (v1 parity).
        std::fs::write(&ack_mode, "fail_once\n").unwrap();
        let _ = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot succeeds when capture hide retry confirms");
        let events_after_retry: Vec<Value> = std::fs::read_to_string(&events_log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(
            events_after_retry
                .iter()
                .any(|e| e["event"] == "retry_ack_sent"),
            "retry_ack_sent must be recorded before second capture: {events_after_retry:?}"
        );
        let shot_count_before_silent = events_after_retry
            .iter()
            .filter(|e| e["event"] == "get_window_state")
            .count();

        // 3. If both the initial hide and its single retry fail to confirm (silent timeout),
        //    screenshot MUST fail closed (`cursor_hide_unconfirmed`, Effect::NotSent) without
        //    ever calling `get_window_state` (v1 ComputerUseCaptureHide.ts:8-31).
        *engine.overlay_hide_ack_timeout.write().unwrap() = Duration::from_millis(80);
        std::fs::write(&ack_mode, "silent\n").unwrap();
        let started = std::time::Instant::now();
        let err = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect_err("screenshot must fail closed when fd 3 hide ack times out");
        assert_eq!(err.code(), "cursor_hide_unconfirmed");
        assert_eq!(err.effect(), Effect::NotSent);
        assert!(
            started.elapsed() >= Duration::from_millis(120)
                && started.elapsed() < Duration::from_secs(5),
            "expected bounded initial+retry hide wait (~160ms), elapsed {:?}",
            started.elapsed()
        );
        let shot_count_after_silent = std::fs::read_to_string(&events_log)
            .unwrap()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|e| e["event"] == "get_window_state")
            .count();
        assert_eq!(
            shot_count_after_silent, shot_count_before_silent,
            "get_window_state must NEVER be called when fd 3 hide confirmation fails"
        );
        // A refused capture leaves the agent cursor where it was (no capture pause before the
        // hide is confirmed), and neither a negative ack nor a closed overlay channel captures.
        // A tracked call first makes this thread's cursor target live, so a capture pause would
        // show up as a Hidden(Capture) phase event.
        engine
            .call(bound_ctx(), AppMethod::GetAccessibilityTree, json!({}))
            .await
            .expect("activate cursor");
        let tracked = events_seen.lock().unwrap().len();
        assert!(
            tracked > 0,
            "the tracked call must emit cursor phase events"
        );
        for mode in ["negative", "close"] {
            std::fs::write(&ack_mode, format!("{mode}\n")).unwrap();
            let error = engine
                .call(bound_ctx(), AppMethod::Screenshot, json!({}))
                .await
                .unwrap_err();
            assert_eq!(error.code(), "cursor_hide_unconfirmed", "mode {mode}");
            let seen = events_seen.lock().unwrap();
            assert!(
                !seen[tracked..]
                    .iter()
                    .any(|e| e.hide_reason == Some(CursorHideReason::Capture)),
                "refused capture paused the agent cursor in mode {mode}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(&events_log)
                .unwrap()
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter(|e| e["event"] == "get_window_state")
                .count(),
            shot_count_before_silent,
            "a negative ack or closed channel must never capture"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fd3_human_input_never_pauses_engine_or_interrupts_the_helper() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let overlay_dir = dir.path().join("overlays");
        std::fs::create_dir_all(&overlay_dir).unwrap();
        let ready = dir.path().join("hi.ready");
        let trigger_real = dir.path().join("hi-real.trigger");
        let sent_real = dir.path().join("hi-real.sent");
        let extra = format!(
            r#"
        if not hasattr(log_event, "_hi_started"):
            log_event._hi_started = True
            import threading
            def watch_overlay():
                try:
                    ov_fd = overlay_fd()
                    per_pid_log = os.path.join({overlay_dir:?}, f"overlay-{{os.getpid()}}.jsonl")
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        with open({ready:?}, "w") as rf:
                            rf.write(str(os.getpid()))
                            rf.flush()
                        for ov_line in ov:
                            with open(per_pid_log, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            msg = json.loads(ov_line)
                            seq = msg.get("seq", 0)
                            cmd = msg.get("command", {{}})
                            if cmd.get("op") == "barrier_goatcua1" and seq > 0:
                                # Write GOATCUA1-tagged event BEFORE ack on the same FIFO overlay
                                # socket so receiving the ack proves the reader processed it.
                                os.write(ov_fd, (json.dumps({{"humanInput": {{"source": "pointer", "ageMs": 5, "userData": {tag}}}}}) + "\n").encode())
                                os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                except Exception:
                    pass
            def watch_hi():
                while not os.path.exists({trigger_real:?}):
                    time.sleep(0.01)
                os.write(overlay_fd(), (json.dumps({{"humanInput": {{"source": "pointer", "ageMs": 5}}}}) + "\n").encode())
                open({sent_real:?}, "w").close()
            threading.Thread(target=watch_overlay, daemon=True).start()
            threading.Thread(target=watch_hi, daemon=True).start()
"#,
            overlay_dir = overlay_dir.display().to_string(),
            ready = ready.display().to_string(),
            trigger_real = trigger_real.display().to_string(),
            sent_real = sent_real.display().to_string(),
            tag = super::super::driver::DRIVER_EVENT_USER_DATA_TAG,
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-hi", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        // Bind + press_key so the input lease judging window is active.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        let wait_ready = std::time::Instant::now();
        while !ready.exists()
            || std::fs::read_to_string(&ready).ok()
                != std::fs::read_to_string(log.with_extension("initialize-ready")).ok()
        {
            assert!(wait_ready.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = engine
            .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
            .await
            .expect("press_key opens judging window");

        // 1. GOATCUA1-tagged event must NOT pause the engine (synchronized via same-socket ack barrier).
        let outcome = {
            let inner = engine.inner.lock().await;
            let driver = inner.driver.as_ref().expect("active driver");
            driver
                .send_overlay_and_wait(json!({"op": "barrier_goatcua1"}), Duration::from_secs(5))
                .await
        };
        assert_eq!(outcome, OverlayHideOutcome::Confirmed);
        assert!(
            !engine.pause().is_paused(),
            "GOATCUA1-tagged event must never pause CUA"
        );

        // 2. A person's real humanInput never pauses the engine (GOAT 1 parity, owner 2026-12-03:
        //    moving the mouse elsewhere must not stop background work) and sends no hide with
        //    reason=human_input, which makes the helper interrupt its in-flight native work. The
        //    barrier's ack comes after the humanInput line on the same fd 3 socket, so the reader
        //    has handled it when the ack arrives.
        std::fs::write(&trigger_real, "go\n").unwrap();
        let wait_sent = std::time::Instant::now();
        while !sent_real.exists() {
            assert!(wait_sent.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let outcome = {
            let inner = engine.inner.lock().await;
            let driver = inner.driver.as_ref().expect("active driver");
            driver
                .send_overlay_and_wait(json!({"op": "barrier_goatcua1"}), Duration::from_secs(5))
                .await
        };
        assert_eq!(outcome, OverlayHideOutcome::Confirmed);
        assert!(
            !engine.pause().is_paused(),
            "a person's ordinary input must not pause computer use"
        );
        let interrupted = std::fs::read_dir(&overlay_dir)
            .unwrap()
            .flatten()
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .flat_map(|raw| {
                raw.lines()
                    .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                    .collect::<Vec<_>>()
            })
            .any(|e| e["command"]["op"] == "hide" && e["command"]["reason"] == "human_input");
        assert!(
            !interrupted,
            "no hide with reason=human_input reaches the helper"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fd3_person_stop_triggers_during_bound_session_without_input_lease() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let ready = dir.path().join("esc.ready");
        let trigger = dir.path().join("esc.trigger");
        let extra = format!(
            r#"
        if not hasattr(log_event, "_bound_esc_started"):
            log_event._bound_esc_started = True
            import threading
            def watch_esc():
                with open({ready:?}, "w") as rf:
                    rf.write("ready\n")
                    rf.flush()
                while not os.path.exists({trigger:?}):
                    time.sleep(0.01)
                os.write(overlay_fd(), b'{{"personStop":"person_esc"}}\n')
            threading.Thread(target=watch_esc, daemon=True).start()
        if name == "get_window_state":
            structured = {{
                "pid": 42,
                "window_id": 7,
                "window_title": "Doc",
                "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                "tree_markdown": "- [0] AXWindow \"Doc\"",
                "elements_complete": True,
                "snapshot_id": "snap-1",
                "elements": [
                    {{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}
                ],
            }}
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result(structured)}})
            handled = True
"#,
            ready = ready.display().to_string(),
            trigger = trigger.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-bound-esc", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        // Bind + observe only (NO input call, so active_until == 0 and no call is in flight).
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        let _ = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("get_window_state");
        assert_eq!(
            engine
                .active_until
                .load(std::sync::atomic::Ordering::Acquire),
            0,
            "observe-only session has no input lease"
        );
        let wait_ready = std::time::Instant::now();
        while !ready.exists() {
            assert!(wait_ready.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        std::fs::write(&trigger, "go\n").unwrap();
        let wait_stop = std::time::Instant::now();
        while !engine.is_emergency_stopped() {
            assert!(
                wait_stop.elapsed() < Duration::from_secs(5),
                "personStop must trigger during an active bound session even without input lease"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn session_lock_halts_sessions_invalidates_readiness_and_unlock_preserves_emergency_stop()
    {
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(None, None, desk);
        let thread = ThreadId::new("t");

        // Seed a cached Ready answer to verify lock/invalidate_readiness clears it.
        *engine.ready.lock().unwrap() = Some((std::time::Instant::now(), AppReadiness::Ready));
        // Only a host that serves computer use reads the cache; elsewhere (Linux CI) readiness
        // answers computer_use_unavailable before it, and the lock checks below come first anyway.
        if super::super::status::serves() {
            assert_eq!(engine.readiness(&thread).await, AppReadiness::Ready);
        }

        // Explicit invalidate_readiness clears the cache.
        engine.invalidate_readiness();
        assert!(engine.ready.lock().unwrap().is_none());

        // Lock clears cached Ready and refuses both readiness and call with `screen_locked`.
        *engine.ready.lock().unwrap() = Some((std::time::Instant::now(), AppReadiness::Ready));
        engine
            .on_session_lock(true, &["screen_locked".to_owned()])
            .await;
        assert!(engine.ready.lock().unwrap().is_none());
        assert_eq!(
            engine.readiness(&thread).await,
            AppReadiness::NotReady {
                code: "screen_locked",
                next_step: "The screen is locked. Ask the person to unlock the screen, then observe and call again.",
            }
        );
        let err = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect_err("call must be refused while locked");
        assert_eq!(err.code(), "screen_locked");
        assert!(err.nothing_sent());
        let state = engine.cua_activity_state();
        assert!(state.session_locked);
        assert!(!state.active);

        // Unlock clears session_locked and keeps ready cache invalidated.
        engine
            .on_session_lock(false, &["screen_unlocked".to_owned()])
            .await;
        assert!(!engine.is_session_locked());
        assert!(engine.ready.lock().unwrap().is_none());

        // Emergency stop must NEVER be lifted by lock -> unlock!
        let _ = engine.emergency_stop_esc().await;
        assert!(engine.is_emergency_stopped());
        engine
            .on_session_lock(true, &["screen_locked".to_owned()])
            .await;
        engine
            .on_session_lock(false, &["screen_unlocked".to_owned()])
            .await;
        assert!(
            engine.is_emergency_stopped(),
            "session unlock must NEVER lift an explicit human emergency stop"
        );
    }

    #[tokio::test]
    async fn refusal_paused_records_resume_card_for_cross_thread_resume() {
        // Trigger a human pause DURING `gate()`'s `desk.run_active()` await (after the initial
        // `paused_at` check passes as None) so `admit()` hits the `Err(Refusal::Paused)` arm!
        struct PauseDuringRunActiveDesk {
            pause: std::sync::Mutex<Option<Arc<std::sync::Mutex<ScreenPause>>>>,
            asked_resume: std::sync::Mutex<Vec<(ThreadId, RunId, i64)>>,
        }
        #[async_trait]
        impl ApprovalDesk for PauseDuringRunActiveDesk {
            async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
                Ok(())
            }
            async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
                Some(AppAnswer::AlwaysAllow)
            }
            async fn run_active(&self, _thread: &ThreadId) -> bool {
                if let Some(pause) = self.pause.lock().unwrap().as_ref() {
                    let t = now_ms();
                    pause
                        .lock()
                        .unwrap()
                        .human_input(t, &[(t, Some(super::super::input_log::InputKind::Pointer))]);
                }
                false
            }
            async fn ask_resume(
                &self,
                thread: &ThreadId,
                run: &RunId,
                paused_at: i64,
            ) -> Result<(), ()> {
                self.asked_resume
                    .lock()
                    .unwrap()
                    .push((thread.clone(), run.clone(), paused_at));
                Ok(())
            }
        }

        let desk = Arc::new(PauseDuringRunActiveDesk {
            pause: std::sync::Mutex::new(None),
            asked_resume: std::sync::Mutex::new(Vec::new()),
        });
        let engine = CuaAppEngine::new(None, None, desk.clone());
        *desk.pause.lock().unwrap() = Some(engine.pause.clone());

        // Seed a lease held by another thread so `admit()` first returns `Err(Refusal::Busy)`
        // and enters `desk.run_active()`, which injects the pause so the second `admit()`
        // returns `Err(Refusal::Paused)`!
        engine
            .record_test_lease(&ThreadId::new("other-thread"))
            .await;
        assert!(engine.pause().paused_at().is_none());

        let now = now_ms();
        let mut inner = engine.inner.lock().await;
        let err = engine
            .gate(&mut inner, &ctx(None, None), &AppNeed::Every, now)
            .await
            .expect_err("Refusal::Paused must refuse with screen_paused");
        assert_eq!(err.code(), "screen_paused");
        let paused_at = engine.pause().paused_at().expect("paused during gate");
        assert_eq!(
            desk.asked_resume.lock().unwrap().as_slice(),
            &[(ThreadId::new("thread-a"), RunId::new("run-1"), paused_at)]
        );
        assert!(
            inner.resume_cards.iter().any(|(at, t, r)| *at == paused_at
                && t == &ThreadId::new("thread-a")
                && r == &RunId::new("run-1")),
            "Err(Refusal::Paused) must sync resume card into inner.resume_cards: {:?}",
            inner.resume_cards
        );
    }

    #[test]
    fn retina_2x_drag_cursor_math_uses_window_points_not_double_scaled_pixels() {
        let mut bound = BoundWindow::new(
            json!({"id": "app-1", "kind": "app", "generation": 1}),
            42,
            7,
            "com.apple.TextEdit".into(),
        );
        let basis = super::super::desktop::frames::Rect {
            x: 0.0,
            y: 0.0,
            w: 800.0,
            h: 600.0,
        };
        bound.window_bounds = Some(basis);
        bound.latest_screenshot = Some(super::super::desktop::target_points::ScreenshotBasis {
            region_id: "full".into(),
            basis,
            pixel_width: 1600.0,
            pixel_height: 1200.0,
            scale: 2.0,
            capture_id: Some("cap-retina".into()),
            point_basis: None,
            point_basis_missing: None,
        });

        // 1. Pixel drag (400, 300) -> (1200, 900) on 2x Retina 1600x1200 shot of 800x600 window:
        //    apply_desktop_pointer_args converts to window points (200, 150) -> (600, 450) with
        //    coordinate_space = "window_points". cua_action_points must produce (0.25, 0.25) -> (0.75, 0.75)!
        let mut args = Map::new();
        args.insert("from_x".into(), json!(400.0));
        args.insert("from_y".into(), json!(300.0));
        args.insert("to_x".into(), json!(1200.0));
        args.insert("to_y".into(), json!(900.0));
        let mut forwarded = args.clone();
        let token_of = |_el: &Map<String, Value>| None;
        let state = pointer_state_for(&bound, true, &token_of);
        let ptr = apply_desktop_pointer_args("drag", &args, &mut forwarded, &state)
            .expect("apply_desktop_pointer_args");
        assert_eq!(forwarded["coordinate_space"], json!("window_points"));
        assert_eq!(ptr.window_point, Some((600.0, 450.0)));
        let pts = cua_action_points("drag", &forwarded, ptr.window_point, Some(&bound), None);
        assert_eq!(pts.len(), 2);
        assert!(!pts[0].1);
        assert!(
            (pts[0].0.fx - 0.25).abs() < 1e-6 && (pts[0].0.fy - 0.25).abs() < 1e-6,
            "from point must be (0.25, 0.25), not 0.5x scaled: {:?}",
            pts[0].0
        );
        assert!(pts[1].1);
        assert!(
            (pts[1].0.fx - 0.75).abs() < 1e-6 && (pts[1].0.fy - 0.75).abs() < 1e-6,
            "to point must be (0.75, 0.75), not 0.5x scaled: {:?}",
            pts[1].0
        );

        // 2. Explicit window_points drag normalizes correctly via `forwarded["window_basis"]`
        //    even when `bound` is None and `apply_desktop_pointer_args` keeps v1's `window_point: None`.
        let mut wp_args = Map::new();
        wp_args.insert("coordinate_space".into(), json!("window_points"));
        wp_args.insert("from_x".into(), json!(200.0));
        wp_args.insert("from_y".into(), json!(150.0));
        wp_args.insert("to_x".into(), json!(600.0));
        wp_args.insert("to_y".into(), json!(450.0));
        let mut wp_forwarded = wp_args.clone();
        let wp_ptr = apply_desktop_pointer_args("drag", &wp_args, &mut wp_forwarded, &state)
            .expect("window_points drag");
        let wp_pts = cua_action_points("drag", &wp_forwarded, wp_ptr.window_point, None, None);
        assert!((wp_pts[0].0.fx - 0.25).abs() < 1e-6 && (wp_pts[0].0.fy - 0.25).abs() < 1e-6);
        assert!((wp_pts[1].0.fx - 0.75).abs() < 1e-6 && (wp_pts[1].0.fy - 0.75).abs() < 1e-6);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn overlay_acting_transitions_to_resting_on_driver_error_and_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let overlay_dir = dir.path().join("overlays");
        std::fs::create_dir_all(&overlay_dir).unwrap();
        let mode_file = dir.path().join("click.mode");
        let click_started = dir.path().join("click.started");
        let click_release = dir.path().join("click.release");
        std::fs::write(&mode_file, "error\n").unwrap();
        let extra = format!(
            r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    per_pid_log = os.path.join({overlay_dir:?}, f"overlay-{{os.getpid()}}.jsonl")
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open(per_pid_log, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name == "press_key":
            mode = open({mode_file:?}).read().strip()
            if mode == "error":
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"code": "permission_denied", "effect": "refused"}}, "refused")}})
                handled = True
            elif mode == "hang":
                with open({click_started:?}, "w") as sf:
                    sf.write("started\n")
                    sf.flush()
                # Held until the test releases it (then consumed), so the next hung call is
                # never queued behind this one; bounded at 10 s.
                hang_deadline = time.monotonic() + 10
                while not os.path.exists({click_release:?}) and time.monotonic() < hang_deadline:
                    time.sleep(0.01)
                if os.path.exists({click_release:?}):
                    os.remove({click_release:?})
                handled = True
"#,
            overlay_dir = overlay_dir.display().to_string(),
            mode_file = mode_file.display().to_string(),
            click_started = click_started.display().to_string(),
            click_release = click_release.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-resting", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");

        // 1. Driver error path: press_key returns error -> acting must transition to resting.
        let _ = engine
            .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
            .await
            .expect_err("refused press_key");

        let phases_after_err = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                    for entry in entries.flatten() {
                        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                            continue;
                        };
                        let phases: Vec<String> = raw
                            .lines()
                            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                            .filter_map(|v| v["command"]["phase"].as_str().map(str::to_owned))
                            .collect();
                        if phases.ends_with(&["acting".to_owned(), "resting".to_owned()]) {
                            return phases;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("driver error must transition acting -> resting");
        assert!(phases_after_err.ends_with(&["acting".to_owned(), "resting".to_owned()]));

        // 2. Cancellation path: future dropped mid-call -> OverlayActingGuard::drop sends resting!
        std::fs::write(&mode_file, "hang\n").unwrap();
        let eng_clone = engine.clone();
        let task = tokio::spawn(async move {
            let _ = eng_clone
                .call(bound_ctx(), AppMethod::PressKey, json!({"key": "b"}))
                .await;
        });
        let wait_start = std::time::Instant::now();
        while !click_started.exists() {
            assert!(wait_start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        task.abort();
        let _ = task.await;

        let phases_after_cancel = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                    for entry in entries.flatten() {
                        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                            continue;
                        };
                        let phases: Vec<String> = raw
                            .lines()
                            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                            .filter_map(|v| v["command"]["phase"].as_str().map(str::to_owned))
                            .collect();
                        let resting_count =
                            phases.iter().filter(|p| p.as_str() == "resting").count();
                        if resting_count >= 2 {
                            return phases;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("cancelled input must transition acting -> resting via drop guard");
        assert_eq!(
            phases_after_cancel.last().map(String::as_str),
            Some("resting"),
            "{phases_after_cancel:?}"
        );

        // 3. Secure input came on while the input was in flight, then the call was cancelled:
        //    the drop guard must hide (secure_input), never redraw the cached resting overlay
        //    over a password field.
        // Release the hung step-2 call and wait (bounded) until the fake consumed the release,
        // so step 3's call is served at once.
        std::fs::remove_file(&click_started).unwrap();
        std::fs::write(&click_release, "go").unwrap();
        let wait_release = std::time::Instant::now();
        while click_release.exists() {
            assert!(
                wait_release.elapsed() < Duration::from_secs(10),
                "fake never consumed the step-2 release"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let eng_clone = engine.clone();
        let task = tokio::spawn(async move {
            let _ = eng_clone
                .call(bound_ctx(), AppMethod::PressKey, json!({"key": "c"}))
                .await;
        });
        let wait_start = std::time::Instant::now();
        while !click_started.exists() {
            assert!(wait_start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        engine
            .secure_input_override
            .store(true, std::sync::atomic::Ordering::Release);
        task.abort();
        let _ = task.await;
        let after_secure_cancel = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                    for entry in entries.flatten() {
                        let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                            continue;
                        };
                        let commands: Vec<Value> = raw
                            .lines()
                            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                            .map(|v| v["command"].clone())
                            .collect();
                        let Some(third_acting) = commands
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| c["phase"] == "acting")
                            .nth(2)
                            .map(|(i, _)| i)
                        else {
                            continue;
                        };
                        if commands.len() > third_acting + 1 {
                            return commands[third_acting + 1..].to_vec();
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("cancelled input under secure input must still hide the overlay");
        assert!(
            !after_secure_cancel
                .iter()
                .any(|c| c["op"] == "show" || c["phase"] == "resting"),
            "secure input cancellation resurrected the overlay: {after_secure_cancel:?}"
        );
        assert!(
            after_secure_cancel
                .iter()
                .any(|c| c["op"] == "hide" && c["reason"] == "secure_input"),
            "{after_secure_cancel:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn executable_app_emits_executable_entry_in_capability_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let state_dir = dir.path().join("cua");
        let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 42, "name": "MyApp", "executable": "/usr/local/bin/my-app"}
            ]})})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                {"pid": 42, "window_id": 7, "app_name": "MyApp", "title": "Main", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}}
            ]})})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-exec-app", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: state_dir.clone(),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let reply = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"name": "MyApp", "window_id": 7}),
            ),
        )
        .await
        .expect("bind executable app");
        assert_eq!(reply.value["binding"]["windowId"], json!(7));

        let manifest_text = std::fs::read_to_string(state_dir.join("capability-manifest.yaml"))
            .expect("manifest written");
        assert!(
            manifest_text.contains(r#"    - executable: "/usr/local/bin/my-app" # names: []"#),
            "manifest must admit executable path via AdmittedApp::Executable:\n{manifest_text}"
        );
        assert!(
            !manifest_text.contains(r#"bundle_id: "/usr/local/bin/my-app""#),
            "manifest must NOT emit bundle_id for executable path:\n{manifest_text}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_end_clears_active_session_and_lease_immediately_and_ignores_person_stop() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let ready = dir.path().join("f1.ready");
        let extra = format!(
            r#"
        if not hasattr(log_event, "_f1_started"):
            log_event._f1_started = True
            import threading
            def watch_overlay():
                try:
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        with open({ready:?}, "w") as rf:
                            rf.write("ready\n")
                            rf.flush()
                        for ov_line in ov:
                            msg = json.loads(ov_line)
                            seq = msg.get("seq", 0)
                            cmd = msg.get("command", {{}})
                            if cmd.get("op") == "barrier_person_stop" and seq > 0:
                                os.write(ov_fd, b'{{"personStop":"person_esc"}}\n')
                                os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
"#,
            ready = ready.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-f1", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        // 1. Bind activates session -> clear_thread_cursors flips active to false immediately.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        assert!(engine.cua_activity_state().active);
        let wait_ready = std::time::Instant::now();
        while !ready.exists() {
            assert!(wait_ready.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        AppEngine::clear_thread_cursors(&engine, "thread-a");
        assert!(
            !engine.cua_activity_state().active,
            "run end must clear active session immediately"
        );

        // Routine Esc over fd 3 after run end must be ignored (verified via same-socket ack barrier).
        let outcome = {
            let inner = engine.inner.lock().await;
            let driver = inner.driver.as_ref().expect("cached driver still alive");
            driver
                .send_overlay_and_wait(json!({"op": "barrier_person_stop"}), Duration::from_secs(5))
                .await
        };
        assert_eq!(outcome, OverlayHideOutcome::Confirmed);
        assert!(
            !engine.is_emergency_stopped(),
            "personStop after run end must be ignored"
        );

        // 2. PressKey opens a 60s input lease -> clear_thread_cursors clears BOTH session & lease
        //    so active flips to false immediately (not waiting 60s).
        let _ = engine
            .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
            .await
            .expect("press_key");
        assert!(engine.cua_activity_state().active);
        assert!(
            engine
                .active_until
                .load(std::sync::atomic::Ordering::Acquire)
                > 0
        );
        AppEngine::clear_thread_cursors(&engine, "thread-a");
        assert!(
            !engine.cua_activity_state().active,
            "run end must immediately clear active lease too"
        );
        assert_eq!(
            engine
                .active_until
                .load(std::sync::atomic::Ordering::Acquire),
            0
        );
    }

    #[tokio::test(start_paused = true)]
    async fn lease_and_session_expiry_automatically_publishes_inactive_activity_state() {
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        let mut rx = engine.watch_cua_activity();
        assert!(!rx.borrow_and_update().active);

        let thread = ThreadId::new("thread-exp");
        engine
            .activity_handle()
            .touch_lease(&thread, now_ms().saturating_add(APP_LEASE_IDLE_MS));
        engine.activity_handle().touch_session(&thread);
        assert!(rx.borrow_and_update().active);

        // Advance Tokio virtual time past APP_LEASE_IDLE_MS with NO further calls:
        // the background expiry timer must automatically publish active == false!
        tokio::time::advance(Duration::from_millis(APP_LEASE_IDLE_MS as u64 + 50)).await;
        tokio::time::timeout(Duration::from_secs(1), rx.changed())
            .await
            .expect("expiry timer must emit CuaActivityState change")
            .expect("watch channel open");
        let after = *rx.borrow_and_update();
        assert!(
            !after.active,
            "activity must flip to inactive after lease/session expiry: {after:?}"
        );
        assert_eq!(
            engine
                .active_until
                .load(std::sync::atomic::Ordering::Acquire),
            0
        );
    }

    #[tokio::test]
    async fn helper_mode_escape_tap_comes_from_helper_and_unlock_never_overwrites_with_host() {
        let dir = tempfile::tempdir().unwrap();
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: dir.path().join("fake-helper"),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

        // Helper mode starts fail-safe false until the helper itself confirms Input Monitoring.
        assert!(
            !engine.cua_activity_state().escape_tap_available,
            "helper mode must default escape_tap_available to false"
        );

        // Updating from helper's grant probe sets escape_tap_available = true.
        engine.update_escape_tap_available(true);
        assert!(engine.cua_activity_state().escape_tap_available);

        // Updating from helper's grant probe to false keeps it false even after lock/unlock
        // (unlock must NEVER overwrite with the host process's CGPreflightListenEventAccess!).
        engine.update_escape_tap_available(false);
        engine
            .on_session_lock(true, &["screen_locked".to_owned()])
            .await;
        engine
            .on_session_lock(false, &["screen_unlocked".to_owned()])
            .await;
        assert!(
            !engine.cua_activity_state().escape_tap_available,
            "unlock in helper mode must not overwrite helper escape_tap_available with host process TCC"
        );

        // Conversely, if helper confirmed true, unlock preserves true until the next helper probe.
        engine.update_escape_tap_available(true);
        engine
            .on_session_lock(false, &["screen_unlocked".to_owned()])
            .await;
        assert!(engine.cua_activity_state().escape_tap_available);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_windows_with_pid_falls_back_to_unfiltered_listing_when_app_not_admitted() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 77, "bundle_id": "com.apple.ActivityMonitor", "name": "Activity Monitor"},
                {"pid": 99, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}
            ]})})
            handled = True
        elif name == "list_windows":
            if "pid" in args:
                # Mirror cua-driver 0.69.0-goat.1 manifest enforcement: pid-scoped list_windows
                # requires the app to be admitted in capability-manifest.yaml.
                manifest_text = ""
                if "--capability-manifest" in sys.argv:
                    idx = sys.argv.index("--capability-manifest")
                    if idx + 1 < len(sys.argv) and os.path.exists(sys.argv[idx + 1]):
                        with open(sys.argv[idx + 1]) as mf:
                            manifest_text = mf.read()
                pid_to_bundle = {77: "com.apple.ActivityMonitor", 99: "com.apple.TextEdit"}
                req_pid = args.get("pid")
                req_bundle = pid_to_bundle.get(req_pid)
                if req_bundle and req_bundle not in manifest_text:
                    send({"jsonrpc": "2.0", "id": req_id, "result": err_result({
                        "status": "refused",
                        "refusal": {
                            "code": "bounded_resource_outside_manifest",
                            "message": f"desktop application pid {req_pid} is outside the capability manifest"
                        }
                    }, f"desktop application pid {req_pid} is outside the capability manifest")})
                    handled = True
                else:
                    send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                        {"pid": 77, "window_id": 701, "title": "Activity Monitor", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 900, "height": 600}}
                    ]})})
                    handled = True
            else:
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                    {"pid": 77, "window_id": 701, "title": "Activity Monitor", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 900, "height": 600}},
                    {"pid": 99, "window_id": 901, "title": "Other", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}}
                ], "count": 2})})
                handled = True
"#;
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "manifest-list-windows", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.path().join("cua"))),
            None,
            desk,
        );

        // Before com.apple.ActivityMonitor is admitted, list_windows({ pid: 77 }) must succeed
        // by falling back to unfiltered display list_windows({}) and filtering to pid 77.
        let reply = wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListWindows, json!({"pid": 77})),
        )
        .await
        .expect("list_windows({pid}) must not fail with unsupported for unadmitted app");
        let windows = reply.value["windows"].as_array().expect("windows array");
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0]["pid"], json!(77));
        assert_eq!(windows[0]["window_id"], json!(701));
        assert!(
            !engine.pause().is_paused(),
            "listing windows must not pause engine"
        );

        // Binding with camelCase bundleId/windowId succeeds and admits com.apple.ActivityMonitor.
        let bound = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundleId": "com.apple.ActivityMonitor", "windowId": 701}),
            ),
        )
        .await
        .expect("bind_app with camelCase bundleId/windowId");
        assert_eq!(bound.value["window_id"], json!(701));
        assert!(!engine.pause().is_paused());

        // Now com.apple.ActivityMonitor IS admitted (inner.admitted is non-empty), while pid 99
        // (com.apple.TextEdit) is NOT admitted: list_windows({ pid: 99 }) must fall back cleanly
        // on bounded_resource_outside_manifest without failing with unsupported.
        let reply_other = engine
            .call(ctx(None, None), AppMethod::ListWindows, json!({"pid": 99}))
            .await
            .expect("list_windows({pid}) for second unadmitted app must fall back cleanly");
        let other_windows = reply_other.value["windows"]
            .as_array()
            .expect("other windows array");
        assert_eq!(other_windows.len(), 1);
        assert_eq!(other_windows[0]["pid"], json!(99));
        assert_eq!(other_windows[0]["window_id"], json!(901));
        assert!(!engine.pause().is_paused());
    }

    #[tokio::test]
    async fn monitored_human_event_respects_active_window_and_still_pauses_after_backward_clock_step()
     {
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(None, None, desk);
        let t0 = now_ms();
        engine
            .active_until
            .store(t0 + 60_000, std::sync::atomic::Ordering::Release);

        // Outside the active lease window -> ignored (does not pause).
        assert!(!record_monitored_human_input(
            &engine.pause,
            &engine.cursor_phases,
            &engine.active_cursor_targets,
            &engine.active_until,
            &engine.live_control_state,
            MonitoredHumanEvent {
                now: t0 + 60_001,
                at: t0 + 60_000,
                kind: super::super::input_log::InputKind::Pointer,
            },
        ));
        assert!(!engine.pause().is_paused());

        // Even if the wall clock stepped backward after monitor start (t_step < t0), a genuine
        // post-start event emitted by monotonic PolledKind MUST still pause the engine.
        let t_step = t0 - 2_000;
        assert!(record_monitored_human_input(
            &engine.pause,
            &engine.cursor_phases,
            &engine.active_cursor_targets,
            &engine.active_until,
            &engine.live_control_state,
            MonitoredHumanEvent {
                now: t_step + 100,
                at: t_step + 50,
                kind: super::super::input_log::InputKind::Keyboard,
            },
        ));
        assert!(engine.pause().is_paused());
        assert_eq!(
            engine
                .availability_diagnostic(&ThreadId::new("thread-a"))
                .await
                .reason,
            AppAvailabilityReason::PausedByHumanInput
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn screenshot_succeeds_and_sync_caches_when_driver_reports_macos_cursor_overlay_unavailable()
     {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def ack_overlay():
                try:
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for line in ov:
                            item = json.loads(line)
                            if item.get("seq"):
                                os.write(ov_fd, (json.dumps({"ack": item["seq"], "ok": True}) + "\n").encode())
                except Exception:
                    pass
            threading.Thread(target=ack_overlay, daemon=True).start()
        if name in ("set_agent_cursor_theme", "set_agent_cursor_motion", "set_agent_cursor_badge", "set_agent_cursor_enabled"):
            send({"jsonrpc": "2.0", "id": req_id, "result": err_result({
                "status": "refused",
                "refusal": {
                    "code": "facility_unavailable",
                    "facility": "macos_cursor_overlay",
                    "message": "macOS agent cursor overlay is unavailable"
                }
            }, "macOS agent cursor overlay is unavailable")})
            handled = True
        elif name == "get_window_state":
            # Minimal valid 1x1 PNG
            png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [
                    {"type": "text", "text": "window"},
                    {"type": "image", "data": png_b64, "mimeType": "image/png"}
                ],
                "structuredContent": {
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-1",
                    "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True
                },
                "isError": False
            }})
            handled = True
"#;
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "cursor-overlay-unavail", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.path().join("cua"))),
            None,
            desk,
        );

        let _bound = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");

        // Take two screenshots back-to-back: both must succeed when overlay facility is unavailable.
        let shot1 = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("first screenshot must succeed");
        assert!(shot1.image.is_some(), "first screenshot must return image");
        let shot2 = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("second screenshot must succeed");
        assert!(shot2.image.is_some(), "second screenshot must return image");

        // Verify no redundant restore calls (enabled: true) were issued and sync short-circuited cleanly.
        let events: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        let restore_calls: Vec<&Value> = events
            .iter()
            .filter(|e| {
                e["tool"] == "set_agent_cursor_enabled" && e["args"]["enabled"] == json!(true)
            })
            .collect();
        assert!(
            restore_calls.is_empty(),
            "must not attempt cursor restore when macos_cursor_overlay is unavailable: {restore_calls:?}"
        );
    }

    // macOS only: the click below uses screenshot-relative points, which the host refuses with
    // "unsupported" off macOS (desktop/target_points.rs UNSUPPORTED_NON_MAC_POINTS).
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn live_cursor_hub_drives_fd3_overlay_with_owner_point_settings_and_nonfatal_run_end() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let overlay_log = dir.path().join("overlay.jsonl");
        let extra = format!(
            r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    with os.fdopen(os.dup(3), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open({overlay_log:?}, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name in ("set_agent_cursor_theme", "set_agent_cursor_motion", "set_agent_cursor_badge", "set_agent_cursor_enabled"):
            send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{
                "status": "refused",
                "refusal": {{
                    "code": "facility_unavailable",
                    "facility": "macos_cursor_overlay",
                    "message": "macOS agent cursor overlay is unavailable"
                }}
            }}, "macOS agent cursor overlay is unavailable")}})
            handled = True
        elif name == "get_window_state":
            png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": [
                    {{"type": "text", "text": "window"}},
                    {{"type": "image", "data": png_b64, "mimeType": "image/png"}}
                ],
                "structuredContent": {{
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-1",
                    "window_bounds": {{"x": 0, "y": 0, "width": 400, "height": 200}},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True
                }},
                "isError": False
            }}}})
            handled = True
"#,
            overlay_log = overlay_log.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-live-cursor", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        let hub = crate::cursor::CursorHub::new();
        let phases = hub.phases();
        CuaAppEngine::attach_cursor_hub(&engine, &hub, phases.clone());

        let (settings_tx, settings_rx) =
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
        engine.attach_settings(settings_rx);

        // 1. Bind a window and take a screenshot (establishing screenshot pixel dimensions).
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");

        let _ = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot");

        // 2. Perform a click at (0.5, 0.5) on the 1x1 screenshot: fd 3 must receive scoped acting
        //    + resting with AgentCursorOwner, rising sequence, nested point {fx: 0.5, fy: 0.5},
        //    and cursor settings.
        let _ = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 0.5, "y": 0.5}))
            .await
            .expect("click");

        // 3. Toggle settings live: cursorWindowBorder=false + cursorNameLabel=Always must keep
        //    the cursor visible with name label even though cua-driver returned facility_unavailable.
        let next_settings = goat2_contracts::HostSettings {
            cursor_window_border: false,
            cursor_name_label: goat2_contracts::CursorNameLabel::Always,
            ..Default::default()
        };
        settings_tx.send(next_settings).unwrap();

        // Wait for the border=false + showNameLabel=true redraw to land on fd 3.
        let read_overlay_cmds = || -> Vec<Value> {
            std::fs::read_to_string(&overlay_log)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .map(|entry| entry["command"].clone())
                .collect()
        };
        let cmds_after_settings = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let cmds = read_overlay_cmds();
                if cmds.iter().any(|c| {
                    c["op"] == json!("show")
                        && c["showCursor"] == json!(true)
                        && c["showBorder"] == json!(false)
                        && c["showNameLabel"] == json!(true)
                }) {
                    return cmds;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("live settings toggle reached fd 3");

        // Verify capture hide used reason="capture".
        assert!(
            cmds_after_settings
                .iter()
                .any(|c| c["op"] == json!("hide") && c["reason"] == json!("capture")),
            "screenshot must send capture hide: {cmds_after_settings:?}"
        );

        // Verify scoped acting & resting commands carried AgentCursorOwner + nested point {fx, fy}.
        let acting = cmds_after_settings
            .iter()
            .find(|c| c["op"] == json!("show") && c["phase"] == json!("acting"))
            .expect("scoped acting show command");
        assert!(acting["identity"]["sequence"].as_u64().unwrap_or(0) >= 1);
        assert!(acting["point"]["fx"].as_f64().is_some());
        assert!(acting["point"]["fy"].as_f64().is_some());
        assert_eq!(acting["showCursor"], json!(true));
        assert_eq!(acting["showBorder"], json!(true));

        let resting = cmds_after_settings
            .iter()
            .find(|c| {
                c["op"] == json!("show")
                    && c["phase"] == json!("resting")
                    && c["identity"].is_object()
            })
            .expect("scoped resting show command");
        assert!(
            resting["identity"]["sequence"].as_u64().unwrap()
                > acting["identity"]["sequence"].as_u64().unwrap()
        );
        assert_eq!(resting["point"], acting["point"]);

        // 4. Finish the run: fd 3 must receive scoped hide with reason="idle" (never a
        //    session-fatal reason like "ended" that would kill McpNativeSession).
        phases.finish_run("run-1");
        let final_cmds = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let cmds = read_overlay_cmds();
                if cmds.iter().any(|c| {
                    c["op"] == json!("hide")
                        && c["phase"] == json!("hidden")
                        && c["identity"].is_object()
                }) {
                    return cmds;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("finish_run scoped hide reached fd 3");

        let run_hide = final_cmds
            .iter()
            .rev()
            .find(|c| c["op"] == json!("hide") && c["identity"].is_object())
            .expect("scoped run hide");
        assert_eq!(run_hide["reason"], json!("idle"));
        assert_eq!(run_hide["phase"], json!("hidden"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bind_only_and_post_screenshot_cleanup_hide_fd3_when_cursor_hub_wired() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let overlay_log = dir.path().join("overlay.jsonl");
        let extra = format!(
            r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    with os.fdopen(os.dup(3), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open({overlay_log:?}, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name == "get_window_state":
            png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": [
                    {{"type": "text", "text": "window"}},
                    {{"type": "image", "data": png_b64, "mimeType": "image/png"}}
                ],
                "structuredContent": {{
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-1",
                    "window_bounds": {{"x": 0, "y": 0, "width": 400, "height": 200}},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True
                }},
                "isError": False
            }}}})
            handled = True
"#,
            overlay_log = overlay_log.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-bind-cleanup", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        let hub = crate::cursor::CursorHub::new();
        let phases = hub.phases();
        CuaAppEngine::attach_cursor_hub(&engine, &hub, phases.clone());

        let read_overlay_cmds = || -> Vec<Value> {
            std::fs::read_to_string(&overlay_log)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .map(|entry| entry["command"].clone())
                .collect()
        };

        // Case A: Bind-only (no click/observe) -> finish_cursor_run("run-1") MUST emit idle hide.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app");
        let count_before_run_end = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let cmds = read_overlay_cmds();
                if cmds.iter().any(|c| c["op"] == json!("show")) {
                    return cmds.len();
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("bind_app show landed on fd 3");

        phases.finish_run("run-1");
        engine.finish_cursor_run("run-1");

        let cmds_a = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let cmds = read_overlay_cmds();
                if cmds.len() > count_before_run_end
                    && cmds[count_before_run_end..]
                        .iter()
                        .any(|c| c["op"] == json!("hide") && c["reason"] == json!("idle"))
                {
                    return cmds;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("bind-only finish_cursor_run emitted idle hide");
        assert!(
            cmds_a[count_before_run_end..]
                .iter()
                .any(|c| c["op"] == json!("hide") && c["reason"] == json!("idle"))
        );

        // Case B: Bind + Screenshot (which pauses phase & restores panel) -> EndForeground MUST emit idle hide.
        let _ = engine
            .call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            )
            .await
            .expect("second bind_app");
        let _ = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot");
        let count_before_end_fg = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let cmds = read_overlay_cmds();
                if cmds.last().is_some_and(|c| c["op"] == json!("show")) {
                    return cmds.len();
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("post-screenshot restore show landed on fd 3");

        let _ = engine
            .call(bound_ctx(), AppMethod::EndForeground, json!({}))
            .await
            .expect("end_foreground");

        let cmds_b = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let cmds = read_overlay_cmds();
                if cmds.len() > count_before_end_fg
                    && cmds[count_before_end_fg..]
                        .iter()
                        .any(|c| c["op"] == json!("hide") && c["reason"] == json!("idle"))
                {
                    return cmds;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("post-screenshot EndForeground emitted idle hide");
        assert!(
            cmds_b[count_before_end_fg..]
                .iter()
                .any(|c| c["op"] == json!("hide") && c["reason"] == json!("idle"))
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bind_overlay_reads_live_settings_under_overlay_bridge_lock() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let overlay_log = dir.path().join("overlay.jsonl");
        let extra = format!(
            r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    with os.fdopen(os.dup(3), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open({overlay_log:?}, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
"#,
            overlay_log = overlay_log.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-settings-race", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        let (settings_tx, settings_rx) =
            tokio::sync::watch::channel(goat2_contracts::HostSettings {
                show_agent_cursor: false,
                cursor_window_border: true,
                ..Default::default()
            });
        engine.attach_settings(settings_rx);

        // Start helper via initial bind_app with border enabled.
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("initial bind_app");

        let read_overlay_cmds = || -> Vec<Value> {
            std::fs::read_to_string(&overlay_log)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .map(|entry| entry["command"].clone())
                .collect()
        };
        let count_before_race = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let cmds = read_overlay_cmds();
                if cmds.iter().any(|c| c["op"] == json!("show")) {
                    return cmds.len();
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("initial bind show landed");

        // Force the exact race ordering:
        // 1. Hold `overlay_bridge` lock while a concurrent bind/show starts on another thread
        //    (so if `show_overlay_for_with_point` read settings before locking, it would capture
        //    `cursor_window_border == true`).
        // 2. While `overlay_bridge` is still held, turn off `cursor_window_border` in settings
        //    and wait until `engine.cursor_config()` reflects `false`.
        // 3. Release `overlay_bridge`: the parked bind/show MUST read the live disabled config
        //    under the lock and NEVER enqueue a stale `show` with `showBorder: true`.
        let bridge_guard = engine.overlay_bridge.lock().unwrap();
        let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let entered_clone = entered.clone();
        let engine_clone = engine.clone();
        let show_thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let inner = engine_clone.inner.lock().await;
                let driver = inner.driver.as_ref().expect("live driver");
                entered_clone.store(true, std::sync::atomic::Ordering::Release);
                engine_clone.show_overlay_for_with_point(
                    driver,
                    Some(&ThreadId::new("t1")),
                    Some("run-1"),
                    7,
                    42,
                    "com.apple.TextEdit",
                    "thinking",
                    None,
                    None,
                    Some("TextEdit"),
                );
            });
        });

        let wait_enter = std::time::Instant::now();
        while !entered.load(std::sync::atomic::Ordering::Acquire) {
            assert!(wait_enter.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        // Give the thread a brief slice to reach the `overlay_bridge.lock()` wait point.
        std::thread::sleep(Duration::from_millis(20));

        settings_tx
            .send(goat2_contracts::HostSettings {
                show_agent_cursor: false,
                cursor_window_border: false,
                ..Default::default()
            })
            .unwrap();
        let wait_cfg = std::time::Instant::now();
        while engine.cursor_config().cursor_window_border {
            assert!(
                wait_cfg.elapsed() < Duration::from_secs(5),
                "cursor_config never observed border disable while bridge lock held"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        drop(bridge_guard);
        show_thread.join().expect("show thread finished cleanly");

        // Flush fd 3 via an acked barrier so all commands emitted by the thread + watcher land.
        {
            let inner = engine.inner.lock().await;
            let driver = inner.driver.as_ref().expect("live driver");
            let outcome = driver
                .send_overlay_and_wait(json!({"op": "barrier"}), Duration::from_secs(5))
                .await;
            assert_eq!(outcome, OverlayHideOutcome::Confirmed);
        }

        let after_cmds = read_overlay_cmds();
        let raced = &after_cmds[count_before_race..];
        assert!(
            !raced.iter().any(|c| c["op"] == json!("show")),
            "bind/show parked on overlay_bridge must never emit a stale show after border disable: {raced:?}"
        );
        assert!(
            raced.iter().any(|c| c["op"] == json!("hide")),
            "disabling border must emit hide: {raced:?}"
        );
    }

    #[tokio::test]
    async fn live_frames_engine_gate_enforces_narrowed_full_access_activity_and_exact_target() {
        use super::super::live_frames::{
            FrameGate, LiveControlProvider, LiveTargetInfo, PreviewFrameWatch, ViewerAsk,
            frame_gate,
        };
        use super::super::private_mode::DisplayMaskPolicy;

        let desk = Arc::new(Desk::default());
        desk.full_access
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let engine = Arc::new(CuaAppEngine::new(None, None, desk.clone()));
        let provider = EngineLiveControlProvider(engine.clone());
        let thread = ThreadId::new("t-narrow");
        let mut call_ctx = ctx(None, None);
        call_ctx.thread = thread.clone();

        // FullAccess auto-admits a lowercase bundle ID on a person-started run without inserting
        // an explicit grant into `live_approved`.
        {
            let mut inner = engine.inner.lock().await;
            engine
                .approved(&mut inner, &call_ctx, "com.apple.notes")
                .await
                .expect("FullAccess must admit lowercase bundle id");
        }
        engine.record_live_target(LiveTargetInfo {
            thread_id: thread.clone(),
            pid: 555,
            window_id: 99,
            app_id: "com.apple.notes".into(),
            bundle_id: Some("com.apple.notes".into()),
            app_name: Some("Notes".into()),
            window_title: Some("Draft".into()),
            updated_at_ms: now_ms(),
        });
        engine.activity_handle().touch_session(&thread);

        let watch = PreviewFrameWatch {
            thread_id: thread.clone(),
            bundle_id: Some("com.apple.notes".into()),
            target: Some("Notes".into()),
            ask: ViewerAsk::clamped(Some(480), Some(500)),
        };
        let mask = DisplayMaskPolicy::default_security(true);

        // Open while FullAccess + live CUA session hold, strictly scoped to the bound admitted app
        // (never an unrestricted `None` wildcard).
        let mut snap = provider.snapshot(&watch).await;
        snap.frames_supported = true;
        match frame_gate(&snap, &mask) {
            FrameGate::Open {
                pid,
                window_id,
                apps,
                ..
            } => {
                assert_eq!(pid, 555);
                assert_eq!(window_id, 99);
                assert_eq!(apps, Some(vec!["com.apple.notes".to_owned()]));
            }
            other => panic!("expected strictly-scoped Open gate, got {other:?}"),
        }

        // Narrowing runtime_mode away from FullAccess during the run MUST immediately close
        // capture with AppNotApproved because no explicit app grant was given.
        desk.full_access
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let mut narrowed = provider.snapshot(&watch).await;
        narrowed.frames_supported = true;
        assert_eq!(
            frame_gate(&narrowed, &mask),
            FrameGate::Closed(goat2_contracts::PreviewFrameNoPicture::AppNotApproved)
        );

        // Restore FullAccess, then expire CUA activity while the thread run is still open:
        // capture MUST stop so it never outlives the activity that arms physical Esc.
        desk.full_access
            .store(true, std::sync::atomic::Ordering::SeqCst);
        engine.activity_handle().clear_thread(&thread);
        let mut idle = provider.snapshot(&watch).await;
        idle.frames_supported = true;
        assert_eq!(
            frame_gate(&idle, &mask),
            FrameGate::Closed(goat2_contracts::PreviewFrameNoPicture::Stopped)
        );

        // Re-arm activity and ask for an explicitly named target ("Safari") that matches no
        // binding: must resolve to WindowUnknown, never silently pick the sole bound window.
        engine.activity_handle().touch_session(&thread);
        let wrong_label_watch = PreviewFrameWatch {
            thread_id: thread.clone(),
            bundle_id: None,
            target: Some("Safari".into()),
            ask: ViewerAsk::clamped(Some(480), Some(500)),
        };
        let mut wrong_label = provider.snapshot(&wrong_label_watch).await;
        wrong_label.frames_supported = true;
        assert_eq!(
            frame_gate(&wrong_label, &mask),
            FrameGate::Closed(goat2_contracts::PreviewFrameNoPicture::WindowUnknown)
        );

        // Bind a second window (window_id=100) in the same app, then promote window 99 as the
        // latest admitted call target: preview selection must follow window 99, not stay on 100.
        engine.record_live_target(LiveTargetInfo {
            thread_id: thread.clone(),
            pid: 555,
            window_id: 100,
            app_id: "com.apple.notes".into(),
            bundle_id: Some("com.apple.notes".into()),
            app_name: Some("Notes".into()),
            window_title: Some("Second Window".into()),
            updated_at_ms: now_ms(),
        });
        assert_eq!(
            engine.resolve_live_target(&watch).map(|t| t.window_id),
            Some(100)
        );
        engine.promote_live_target(&thread, 555, 99);
        assert_eq!(
            engine.resolve_live_target(&watch).map(|t| t.window_id),
            Some(99)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn live_frames_observe_promotes_bound_window_before_driver_dispatch() {
        use super::super::live_frames::{PreviewFrameWatch, ViewerAsk};

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let pending = dir.path().join("observe-pending");
        let release = dir.path().join("observe-release");
        let extra = format!(
            r#"
        if name == "list_windows":
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": [{{"type": "text", "text": "windows"}}],
                "structuredContent": {{
                    "windows": [
                        {{"pid": 42, "window_id": 7, "title": "Window A", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}, "is_on_screen": True}},
                        {{"pid": 42, "window_id": 8, "title": "Window B", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {{"x": 20, "y": 20, "width": 400, "height": 300}}, "is_on_screen": True}}
                    ],
                    "count": 2,
                    "authoritative_window_ids": [7, 8]
                }},
                "isError": False
            }}}})
            handled = True
        elif name == "get_window_state" and args.get("window_id") == 8:
            with open({pending:?}, "w") as f:
                f.write("held")
            while not os.path.exists({release:?}):
                time.sleep(0.01)
            send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{
                "status": "refused",
                "refusal": {{"code": "busy", "message": "simulated observe failure"}}
            }}, "simulated observe failure")}})
            handled = True
"#,
            pending = pending.display().to_string(),
            release = release.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "observe-promote", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.path().join("cua"))),
            None,
            desk,
        ));

        // Bind window B (8) first, then bind window A (7) so A is initially selected.
        let _bound_b = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 8}),
            ),
        )
        .await
        .expect("bind window B");
        let bound_a = engine
            .call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            )
            .await
            .expect("bind window A");
        let _ = bound_a;

        let watch = PreviewFrameWatch {
            thread_id: startup_ctx().thread,
            bundle_id: Some("com.apple.TextEdit".into()),
            target: Some("TextEdit".into()),
            ask: ViewerAsk::clamped(Some(480), Some(500)),
        };
        assert_eq!(
            engine.resolve_live_target(&watch).map(|t| t.window_id),
            Some(7),
            "window A must be selected initially after binding B then A"
        );

        // Call observe targeting window B while the fake driver holds get_window_state(8).
        let observe_ctx = startup_ctx_from(ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 8,
            }),
            Some(
                json!({"id": "win-b", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
            ),
        ));
        let engine_for_call = engine.clone();
        let observe_task = tokio::spawn(async move {
            engine_for_call
                .call(observe_ctx, AppMethod::GetWindowState, json!({}))
                .await
        });

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !pending.exists() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "fake driver did not receive held observe call for window B"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Window B MUST already be promoted while the driver reply is still pending!
        assert_eq!(
            engine.resolve_live_target(&watch).map(|t| t.window_id),
            Some(8),
            "observe must promote window B before driver dispatch, not on Ok"
        );

        // Release the driver with an error reply: window B must remain promoted.
        std::fs::write(&release, b"go").unwrap();
        let err = tokio::time::timeout(Duration::from_secs(5), observe_task)
            .await
            .expect("observe join timeout")
            .expect("observe task join")
            .expect_err("simulated driver error");
        assert!(!err.code().is_empty());
        assert_eq!(
            engine.resolve_live_target(&watch).map(|t| t.window_id),
            Some(8),
            "failed observe reply must not revert live preview target back to window A"
        );
    }

    /// N5 x N8 merge: with `CursorHub` attached (as the host always does), the native overlay is
    /// driven by the hub and the input path skips its own overlay show; the live preview target
    /// must still follow the window the agent acts in.
    #[cfg(unix)]
    #[tokio::test]
    async fn live_frames_input_promotes_bound_window_when_cursor_hub_wired() {
        use super::super::live_frames::{PreviewFrameWatch, ViewerAsk};

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [{"type": "text", "text": "windows"}],
                "structuredContent": {
                    "windows": [
                        {"pid": 42, "window_id": 7, "title": "Window A", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}, "is_on_screen": True},
                        {"pid": 42, "window_id": 8, "title": "Window B", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {"x": 20, "y": 20, "width": 400, "height": 300}, "is_on_screen": True}
                    ],
                    "count": 2,
                    "authoritative_window_ids": [7, 8]
                },
                "isError": False
            }})
            handled = True
"#;
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "input-promote-hub", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.path().join("cua"))),
            None,
            desk,
        ));
        let hub = crate::cursor::CursorHub::new();
        CuaAppEngine::attach_cursor_hub(&engine, &hub, hub.phases());

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 8}),
            ),
        )
        .await
        .expect("bind window B");
        engine
            .call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            )
            .await
            .expect("bind window A");

        let watch = PreviewFrameWatch {
            thread_id: startup_ctx().thread,
            bundle_id: Some("com.apple.TextEdit".into()),
            target: Some("TextEdit".into()),
            ask: ViewerAsk::clamped(Some(480), Some(500)),
        };
        assert_eq!(
            engine.resolve_live_target(&watch).map(|t| t.window_id),
            Some(7),
            "window A must be selected after binding B then A"
        );

        let click_ctx = startup_ctx_from(ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 8,
            }),
            Some(
                json!({"id": "win-b", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
            ),
        ));
        let _ = engine
            .call(click_ctx, AppMethod::Click, json!({"x": 5, "y": 5}))
            .await;
        assert_eq!(
            engine.resolve_live_target(&watch).map(|t| t.window_id),
            Some(8),
            "an input in window B must promote it as the live preview target with the cursor hub wired"
        );
    }

    /// N5 x N8 merge: a screenshot whose reply names another window retires the binding (N5
    /// also unbinds its overlay aliases there); the live preview must drop that window too (N8).
    #[cfg(unix)]
    #[tokio::test]
    async fn live_frames_capture_eviction_drops_the_live_target() {
        use super::super::live_frames::{PreviewFrameWatch, ViewerAsk};

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [{"type": "text", "text": "windows"}],
                "structuredContent": {
                    "windows": [
                        {"pid": 42, "window_id": 7, "title": "Window A", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}, "is_on_screen": True}
                    ],
                    "count": 1,
                    "authoritative_window_ids": [7]
                },
                "isError": False
            }})
            handled = True
        elif name == "get_window_state":
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [{"type": "text", "text": "window"}],
                "structuredContent": {
                    "pid": 42,
                    "window_id": 8,
                    "window_title": "Other",
                    "window_bounds": {"x": 0, "y": 0, "w": 400, "h": 300},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Other\"",
                    "elements_complete": True,
                    "snapshot_id": "snap-1",
                    "elements": []
                },
                "isError": False
            }})
            handled = True
"#;
        // A plain driver (no helper overlay channel), so the capture's cursor hide needs no ack.
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "capture-evict-live", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        let hub = crate::cursor::CursorHub::new();
        CuaAppEngine::attach_cursor_hub(&engine, &hub, hub.phases());

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind window A");
        let watch = PreviewFrameWatch {
            thread_id: startup_ctx().thread,
            bundle_id: Some("com.apple.TextEdit".into()),
            target: Some("TextEdit".into()),
            ask: ViewerAsk::clamped(Some(480), Some(500)),
        };
        assert_eq!(
            engine.resolve_live_target(&watch).map(|t| t.window_id),
            Some(7),
            "the bound window is the live target"
        );

        let shot_ctx = startup_ctx_from(ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 7,
            }),
            Some(
                json!({"id": "win-a", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
            ),
        ));
        let err = engine
            .call(shot_ctx, AppMethod::Screenshot, json!({}))
            .await
            .expect_err("a reply naming another window must refuse the screenshot");
        assert_eq!(err.code(), "stale_reference");
        assert_eq!(
            engine.resolve_live_target(&watch).map(|t| t.window_id),
            None,
            "a retired binding must leave the live preview"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn embedded_daemon_default_transport_cursor_frames_forgets_and_monotonic_turn_ended() {
        let dir = tempfile::Builder::new()
            .prefix("cua-emb-e2e-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid": 42,
                "window_id": 7,
                "window_title": "Doc",
                "window_bounds": {"x": 100, "y": 200, "width": 400, "height": 300},
                "tree_markdown": "- [0] AXWindow \"Doc\"\n  - [1] AXButton \"Go\"",
                "elements_complete": True,
                "snapshot_id": "snap-emb-1",
                "elements": [
                    {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 100, "y": 200, "w": 400, "h": 300}},
                    {"element_index": 1, "element_token": "t1", "parent_index": 0, "role": "AXButton", "label": "Go", "frame": {"x": 150, "y": 250, "w": 80, "h": 30}}
                ]
            })})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "emb-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        assert_eq!(launch.default_transport(), DriverTransport::EmbeddedDaemon);
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");
        {
            let inner = engine.inner.lock().await;
            assert_eq!(
                inner.driver.as_ref().expect("driver").transport(),
                DriverTransport::EmbeddedDaemon
            );
        }

        let obs = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        let btn_ref = obs.value["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["index"] == 1)
            .unwrap()["ref"]
            .clone();
        engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": btn_ref}),
            )
            .await
            .expect("click");

        // Subagent stop with distinct key must NOT clobber parent rank or tear down driver.
        engine
            .on_turn_ended("thread-a:subagent:s1", 1, TurnEndReason::SubagentStop)
            .await;
        assert!(engine.inner.lock().await.driver.is_some());

        // Monotonic parent turn_ended: rank 5 runs; stale rank 4 and duplicate rank 5 are ignored.
        engine
            .on_turn_ended("thread-a", 5, TurnEndReason::Stop)
            .await;
        engine
            .on_turn_ended("thread-a", 4, TurnEndReason::Interrupt)
            .await;
        engine
            .on_turn_ended("thread-a", 5, TurnEndReason::Interrupt)
            .await;

        let events: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let cursor_frames: Vec<&Value> = events
            .iter()
            .filter(|e| e.get("daemon_method").and_then(Value::as_str) == Some("host_cursor_frame"))
            .collect();
        assert!(
            cursor_frames.len() >= 2,
            "expected acting + resting host_cursor_frame events, got {cursor_frames:?}"
        );
        let expected_epoch = engine.cursor_emitter.lock().await.epoch();
        assert_eq!(cursor_frames[0]["args"]["epoch"], expected_epoch);
        assert_eq!(cursor_frames[0]["args"]["generation"], 1);
        assert_eq!(cursor_frames[0]["args"]["pressed"], true);
        assert_eq!(cursor_frames[1]["args"]["generation"], 2);
        assert_eq!(cursor_frames[1]["args"]["pressed"], false);

        let turn_ends: Vec<&Value> = events
            .iter()
            .filter(|e| e.get("daemon_method").and_then(Value::as_str) == Some("turn_ended"))
            .collect();
        assert_eq!(
            turn_ends.len(),
            2,
            "only subagent(1) and parent(5) should fire: {turn_ends:?}"
        );
        assert_eq!(turn_ends[0]["args"]["session_id"], "thread-a:subagent:s1");
        assert_eq!(turn_ends[0]["args"]["reason"], "subagent_stop");
        assert_eq!(turn_ends[1]["args"]["session_id"], "thread-a");
        assert_eq!(turn_ends[1]["args"]["turn_id"], "turn-5");
        assert_eq!(turn_ends[1]["args"]["reason"], "stop");

        let forgets: Vec<&Value> = events
            .iter()
            .filter(|e| {
                e.get("daemon_method").and_then(Value::as_str) == Some("host_cursor_forget")
            })
            .collect();
        assert!(
            !forgets.is_empty(),
            "on_turn_ended must forget active host cursors"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn on_turn_ended_escalates_to_process_kill_when_daemon_wedges_past_timeout() {
        let dir = tempfile::Builder::new()
            .prefix("cua-turn-wedge-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, os, socket, sys, threading, time
sock_path = sys.argv[sys.argv.index("--socket") + 1]
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(16)
while True:
    conn, _ = srv.accept()
    with conn:
        data = b""
        while b"\n" not in data:
            chunk = conn.recv(65536)
            if not chunk:
                break
            data += chunk
        if not data:
            continue
        req = json.loads(data.decode("utf-8").strip())
        m = req.get("method")
        if m == "metadata":
            resp = {{"ok": True, "result": {{"driver_version": {ver:?}, "embedded": True, "pid": os.getpid()}}}}
            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
        elif m == "call":
            name = req.get("name")
            if name == "list_apps":
                st = {{"apps": [{{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}}]}}
            elif name == "list_windows":
                st = {{"windows": [{{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}]}}
            elif name == "set_agent_cursor_enabled":
                st = {{"session": "goat-host", "enabled": True}}
            else:
                st = {{}}
            resp = {{"ok": True, "result": {{"content": [{{"type": "text", "text": "ok"}}], "structuredContent": st, "isError": False}}}}
            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
        elif m == "turn_ended":
            time.sleep(10)
"#,
            ver = super::super::pin::DRIVER_VERSION
        );
        let exe = write_fake_mcp_executable(dir.path(), "wedged-turn-end", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);
        *engine.turn_ended_timeout_override.write().unwrap() = Some(Duration::from_millis(150));

        engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .expect("list_apps");
        let pid = engine
            .inner
            .lock()
            .await
            .driver
            .as_ref()
            .expect("running")
            .pid()
            .expect("pid");

        engine.on_turn_ended("t", 1, TurnEndReason::Interrupt).await;

        assert!(
            engine.inner.lock().await.driver.is_none(),
            "wedged daemon must be killed and evicted on turn_ended timeout"
        );
        // Verify process is dead.
        let mut exited = false;
        for _ in 0..40 {
            let alive = unsafe { libc::kill(pid as i32, 0) == 0 };
            if !alive {
                exited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let _ = log;
        assert!(exited, "wedged daemon pid {pid} must be terminated");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_suspect_recycles_connection_without_replaying_mutations() {
        let dir = tempfile::Builder::new()
            .prefix("cua-timeout-rec-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        // The slow mutation is press_key: it reaches the driver on every OS, while a pixel click
        // off macOS is refused (stale_reference, nothing sent) without a screenshot basis. The
        // driver proves it received the key, then never answers, so only the call deadline can
        // end the call, however loaded the machine is. The recycle below kills this driver.
        let received = log.with_extension("mutation-received");
        let extra = format!(
            r#"
        if name == "press_key":
            with open({received:?}, "w") as marker:
                marker.write(str(os.getpid()))
            time.sleep(120)
            handled = True
"#,
            received = received.display().to_string(),
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "timeout-rec-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");
        let (gen1, pid1) = {
            let inner = engine.inner.lock().await;
            (inner.generation, inner.driver.as_ref().unwrap().pid())
        };

        // Order marker before deadline: the marker wait is bounded at 10 s and runs while the
        // call is pending; the call deadline (20 s) can only expire after the marker was seen.
        let mut slow_ctx = bound_ctx();
        slow_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let call = engine.call(slow_ctx, AppMethod::PressKey, json!({"key": "a"}));
        tokio::pin!(call);
        let marker_wait = tokio::time::timeout(Duration::from_secs(10), async {
            while !received.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        tokio::select! {
            biased;
            result = &mut call => panic!(
                "press_key ended (ok: {}) before the driver proved it received it",
                result.is_ok()
            ),
            seen = marker_wait => seen.expect("driver did not receive press_key within 10 s"),
        }
        let err = call.await.expect_err("unanswered press_key must time out");
        assert_eq!(err.code(), "unknown_outcome");
        assert_eq!(err.effect(), Effect::Unknown);
        assert!(
            engine.inner.lock().await.timeout_suspect,
            "timeout must mark connection timeout_suspect"
        );

        // Next call must recycle the driver connection and never replay the timed-out press_key.
        engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .expect("list_apps after recycle");
        let (gen2, pid2, suspect_after) = {
            let inner = engine.inner.lock().await;
            (
                inner.generation,
                inner.driver.as_ref().unwrap().pid(),
                inner.timeout_suspect,
            )
        };
        assert_eq!(gen2, gen1 + 1, "generation must bump on timeout recycle");
        assert_ne!(pid2, pid1, "driver process must be replaced");
        assert!(!suspect_after);
        assert_eq!(
            engine.cursor_emitter.lock().await.epoch(),
            gen2 + 1,
            "cursor emitter epoch must advance on reconnect"
        );

        // The recycled driver was still blocked in press_key; the recycle must have stopped it.
        let old_pid = pid1.expect("first driver pid") as i32;
        let old_gone = tokio::time::timeout(Duration::from_secs(10), async {
            while unsafe { libc::kill(old_pid, 0) == 0 } {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(
            old_gone.is_ok(),
            "recycled driver pid {old_pid} must be stopped"
        );

        let press_count = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter(|l| {
                serde_json::from_str::<Value>(l)
                    .ok()
                    .and_then(|v| v.get("tool").and_then(Value::as_str).map(str::to_owned))
                    .as_deref()
                    == Some("press_key")
            })
            .count();
        assert_eq!(press_count, 1, "timed-out mutation must NEVER be replayed");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn zero_rt_crash_loop_breaker_and_respawn_cap_preserve_pause() {
        let dir = tempfile::Builder::new()
            .prefix("cua-crashloop-")
            .tempdir_in("/tmp")
            .unwrap();
        let exe = write_fake_mcp_executable(dir.path(), "crash-immediately", "#!/bin/sh\nexit 1\n");
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);
        *engine.crash_loop_cooldown_override.write().unwrap() = Some(Duration::from_millis(120));

        // 3 consecutive crashes with 0 answered calls open the breaker.
        let e1 = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(e1.code(), "computer_use_unavailable");
        let e2 = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(e2.code(), "computer_use_unavailable");
        let e3 = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(e3.code(), "computer_use_crash_loop");
        assert!(e3.nothing_sent());

        // Immediate retry while breaker is open stays fail-closed without spawning.
        let e4 = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(e4.code(), "computer_use_crash_loop");

        // User pause state must remain intact across driver drop/recovery.
        let now = now_ms();
        engine.pause().human_input(now, &[(now, None)]);
        assert!(engine.pause().is_paused());
        engine.record_driver_drop().await;
        assert!(
            engine.pause().is_paused(),
            "user pause must survive driver drop/recovery"
        );
        engine.pause().resume(now_ms());

        // Wait for cooldown and verify bounded respawn cap trips breaker.
        tokio::time::sleep(Duration::from_millis(150)).await;
        *engine.respawn_cap_override.write().unwrap() = Some((1, Duration::from_secs(60)));
        let cap_err = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(cap_err.code(), "computer_use_crash_loop");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn startup_timeout_reports_exact_phase_endpoint_ready_and_metadata() {
        let dir = tempfile::Builder::new()
            .prefix("cua-phase-")
            .tempdir_in("/tmp")
            .unwrap();
        // Each fake driver proves it reached its phase with a marker file, then blocks on stdin
        // (it exits when the engine drops it; kill_on_drop also stops it) and never advances.
        // The call starts with no live deadline: the engine's startup deadline is replaced by a
        // test trigger (`startup_deadline_trigger`) and the context deadline is an hour away. The
        // test waits in real time, bounded and while the call is pending, for the marker and for
        // the engine to report the intended phase, and only then fires the deadline. The
        // phase-naming timeout message proves the call-deadline path ran: a handshake timeout
        // would say the driver did not start. The handshake limit is raised from 10 s to 60 s for
        // this thread (guard restores it), above the 30 s readiness bound, so a slow fake under
        // load is never cut off by it before it proves readiness.
        const READY_BOUND: Duration = Duration::from_secs(30);
        const NO_LIVE_DEADLINE: Duration = Duration::from_secs(3600);
        let _start_timeout = crate::cua::driver::override_daemon_start_timeout_for_current_thread(
            Duration::from_secs(60),
        );

        // Phase 1: spawned, never binds its socket -> endpoint_ready timeout.
        let started = dir.path().join("slow-endpoint.started");
        let slow_endpoint = write_fake_mcp_executable(
            dir.path(),
            "slow-endpoint",
            &format!(
                r#"#!/usr/bin/env python3
import select, sys
with open({started:?}, "w") as marker:
    marker.write("started")
select.select([sys.stdin], [], [], 60)
"#,
                started = started.display().to_string(),
            ),
        );
        let engine1 = CuaAppEngine::new(
            Some(DriverLaunch {
                executable: slow_endpoint,
                state_dir: dir.path().join("cua1"),
                helper: None,
            }),
            None,
            Arc::new(Desk::default()),
        );
        let trigger1 = Arc::new(tokio::sync::Notify::new());
        *engine1.startup_deadline_trigger.write().unwrap() = Some(trigger1.clone());
        let mut c1 = startup_ctx();
        c1.deadline = tokio::time::Instant::now() + NO_LIVE_DEADLINE;
        let call1 = engine1.call(c1, AppMethod::ListApps, json!({}));
        tokio::pin!(call1);
        let ready1 = tokio::time::timeout(READY_BOUND, async {
            while !(started.exists()
                && engine1.last_startup_phase() == DriverStartupPhase::EndpointReady)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        tokio::select! {
            biased;
            result = &mut call1 => panic!(
                "startup ended (ok: {}) before the driver proved endpoint_ready",
                result.is_ok()
            ),
            seen = ready1 => seen.expect("fake driver did not start within the readiness bound"),
        }
        trigger1.notify_one();
        let err1 = call1.await.unwrap_err();
        assert_eq!(
            engine1.last_startup_phase(),
            DriverStartupPhase::EndpointReady
        );
        assert!(
            err1.message().contains("endpoint_ready"),
            "unexpected message: {}",
            err1.message()
        );

        // Phase 2: binds its socket, never answers metadata -> metadata timeout.
        let bound = dir.path().join("slow-meta.bound");
        let slow_meta = write_fake_mcp_executable(
            dir.path(),
            "slow-meta",
            &format!(
                r#"#!/usr/bin/env python3
import select, socket, sys
sock_path = sys.argv[sys.argv.index("--socket") + 1]
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(4)
with open({bound:?}, "w") as marker:
    marker.write("bound")
select.select([sys.stdin], [], [], 60)
"#,
                bound = bound.display().to_string(),
            ),
        );
        let engine2 = CuaAppEngine::new(
            Some(DriverLaunch {
                executable: slow_meta,
                state_dir: dir.path().join("cua2"),
                helper: None,
            }),
            None,
            Arc::new(Desk::default()),
        );
        let trigger2 = Arc::new(tokio::sync::Notify::new());
        *engine2.startup_deadline_trigger.write().unwrap() = Some(trigger2.clone());
        let mut c2 = startup_ctx();
        c2.deadline = tokio::time::Instant::now() + NO_LIVE_DEADLINE;
        let call2 = engine2.call(c2, AppMethod::ListApps, json!({}));
        tokio::pin!(call2);
        let ready2 = tokio::time::timeout(READY_BOUND, async {
            while !(bound.exists() && engine2.last_startup_phase() == DriverStartupPhase::Metadata)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        tokio::select! {
            biased;
            result = &mut call2 => panic!(
                "startup ended (ok: {}) before the driver proved its socket was bound",
                result.is_ok()
            ),
            seen = ready2 => seen.expect("fake driver did not bind within the readiness bound"),
        }
        trigger2.notify_one();
        let err2 = call2.await.unwrap_err();
        assert_eq!(engine2.last_startup_phase(), DriverStartupPhase::Metadata);
        assert!(
            err2.message().contains("metadata"),
            "unexpected message: {}",
            err2.message()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn opt_in_params_cached_zoom_and_stale_generation_coordinate_guard() {
        let dir = tempfile::Builder::new()
            .prefix("cua-optin-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let tiny_png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
        let extra = format!(
            r#"
        if name == "get_window_state":
            if args.get("include_screenshot"):
                send({{"jsonrpc":"2.0","id":req_id,"result":{{
                    "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/png","data":{tiny_png_b64:?}}}],
                    "structuredContent":{{
                        "pid":42,"window_id":7,"window_title":"Doc","snapshot_id":"snap-z1",
                        "window_bounds":{{"x":0,"y":0,"w":400,"h":300}},
                        "screenshot_width":1,"screenshot_height":1
                    }},
                    "isError":False
                }}}})
            else:
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                    "pid":42,"window_id":7,"window_title":"Doc",
                    "window_bounds":{{"x":0,"y":0,"width":400,"height":300}},
                    "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXTextField \"Note\"",
                    "elements_complete":True,"snapshot_id":"snap-z1",
                    "elements":[
                        {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":400,"h":300}}}},
                        {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextField","label":"Note","frame":{{"x":10,"y":10,"w":100,"h":30}}}}
                    ]
                }})}})
            handled = True
        elif name == "zoom":
            if args.get("x2") == 99:
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{"effect":"refused","code":"screenshot_required","recovery_action":"use_different_tool"}},"cache miss")}})
            else:
                send({{"jsonrpc":"2.0","id":req_id,"result":{{
                    "content":[{{"type":"image","mimeType":"image/png","data":{tiny_png_b64:?}}}],
                    "structuredContent":{{
                        "crop_origin":{{"x":10,"y":20}},
                        "scale_x":2.0,"scale_y":2.0,
                        "source_snapshot_id":"snap-z1"
                    }},
                    "isError":False
                }}}})
            handled = True
        elif name in ("type_text", "press_key"):
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"status":"ok","dispatched":True,"effect":"confirmed","focused":True}})}})
            handled = True
"#
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "optin-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        // Cached zoom before any screenshot fails closed with screenshot_required.
        let no_frame = engine
            .call(
                bound_ctx(),
                AppMethod::Screenshot,
                json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 50, "y2": 60}),
            )
            .await
            .unwrap_err();
        assert_eq!(no_frame.code(), "screenshot_required");
        assert!(no_frame.nothing_sent());

        // Opt-in observe params forwarded cleanly; invalid values rejected NotSent.
        let bad_settle = engine
            .call(
                bound_ctx(),
                AppMethod::GetWindowState,
                json!({"settle_before_read_ms": 999}),
            )
            .await
            .unwrap_err();
        assert_eq!(bad_settle.code(), "invalid_argument");

        engine
            .call(
                bound_ctx(),
                AppMethod::GetWindowState,
                json!({"compact_tree": true, "settle_before_read_ms": 50}),
            )
            .await
            .expect("first observe");
        engine
            .call(
                bound_ctx(),
                AppMethod::GetWindowState,
                json!({"diff_from_snapshot_id": "snap-z1", "compact_tree": true}),
            )
            .await
            .expect("diff observe");

        // Fresh screenshot enables cached_zoom hit; driver cache eviction fails closed screenshot_required.
        engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot");
        let zoom_hit = engine
            .call(
                bound_ctx(),
                AppMethod::Screenshot,
                json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 50, "y2": 60}),
            )
            .await
            .expect("cached_zoom hit");
        assert_eq!(zoom_hit.value["source_snapshot_id"], "snap-z1");
        assert_eq!(zoom_hit.value["scale_x"], 2.0);
        assert!(zoom_hit.image.is_some());

        let zoom_miss = engine
            .call(
                bound_ctx(),
                AppMethod::Screenshot,
                json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 99, "y2": 60}),
            )
            .await
            .unwrap_err();
        assert_eq!(zoom_miss.code(), "screenshot_required");
        assert!(zoom_miss.nothing_sent());

        // type_budget_ms & guard_affirmative_submit validation and forwarding.
        let bad_budget = engine
            .call(
                bound_ctx(),
                AppMethod::TypeText,
                json!({"text": "hi", "type_budget_ms": 0}),
            )
            .await
            .unwrap_err();
        assert_eq!(bad_budget.code(), "invalid_argument");
        engine
            .call(
                bound_ctx(),
                AppMethod::TypeText,
                json!({"text": "hi", "type_budget_ms": 250, "guard_affirmative_submit": true}),
            )
            .await
            .expect("type_text");
        engine
            .call(
                bound_ctx(),
                AppMethod::PressKey,
                json!({"key": "return", "guard_affirmative_submit": true}),
            )
            .await
            .expect("press_key");

        // Force driver generation bump via timeout_suspect; stale coordinate click must fail closed.
        engine.inner.lock().await.timeout_suspect = true;
        let stale_click = engine
            .call(bound_ctx(), AppMethod::Click, json!({"x": 40, "y": 40}))
            .await
            .unwrap_err();
        assert_eq!(stale_click.code(), "stale_reference");
        assert!(stale_click.nothing_sent());

        // Cached zoom after generation change must also fail closed screenshot_required.
        let stale_zoom = engine
            .call(
                bound_ctx(),
                AppMethod::Screenshot,
                json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 50, "y2": 60}),
            )
            .await
            .unwrap_err();
        assert_eq!(stale_zoom.code(), "screenshot_required");

        let events: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(events.iter().any(|e| {
            e["tool"] == "get_window_state"
                && e["args"]["diff_from_snapshot_id"] == "snap-z1"
                && e["args"]["compact_tree"] == true
        }));
        assert!(events.iter().any(|e| {
            e["tool"] == "type_text"
                && e["args"]["type_budget_ms"] == 250
                && e["args"]["guard_affirmative_submit"] == true
        }));
        assert!(events.iter().any(|e| {
            e["tool"] == "press_key" && e["args"]["guard_affirmative_submit"] == true
        }));
        assert!(
            !events.iter().any(|e| e["tool"] == "click"),
            "stale coordinate click must never reach the recycled driver"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wait_for_preserves_category_evidence_releases_inner_and_detects_generation_change() {
        let dir = tempfile::Builder::new()
            .prefix("cua-waitfor-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "verify_state":
            count_file = LOG_PATH + ".verify_count"
            n = int(open(count_file).read().strip()) if os.path.exists(count_file) else 0
            n += 1
            with open(count_file, "w") as cf:
                cf.write(str(n))
            expect = (args.get("expect") or [{}])[0]
            label = ((expect.get("element") or {}).get("selector") or {}).get("label_contains")
            if label == "Instant":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"status":"satisfied"})})
            elif label == "PollOnce":
                status = "satisfied" if n < 3 else "unsatisfied"
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"status":status})})
            else:
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"status":"satisfied"})})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "waitfor-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        // 1. Preserves WaitOutcome.category and WaitOutcome.evidence.
        let instant = engine
            .call(
                bound_ctx(),
                AppMethod::WaitFor,
                json!({"name": "Instant", "timeoutMs": 1000}),
            )
            .await
            .expect("instant wait");
        assert_eq!(instant.value["met"], true);
        assert_eq!(instant.value["category"], "confirmed");
        assert_eq!(instant.value["evidence"], json!(["verify_state:satisfied"]));

        // 2. Releases `inner` mutex between poll ticks (and fails fast when generation bumps).
        let engine_for_wait = engine.clone();
        let wait_task = tokio::spawn(async move {
            engine_for_wait
                .call(
                    bound_ctx(),
                    AppMethod::WaitFor,
                    json!({"gone": true, "name": "Slow", "timeoutMs": 3000}),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(40)).await;
        let locked = tokio::time::timeout(Duration::from_millis(250), engine.inner.lock())
            .await
            .expect("inner mutex must NOT be held across waitFor poll sleeps");
        let mut inner = locked;
        inner.generation += 1;
        drop(inner);

        let err = wait_task
            .await
            .expect("join")
            .expect_err("waitFor must fail fast when connection_generation changes");
        assert_eq!(err.code(), "unavailable");
        assert!(err.nothing_sent());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn desktop_live_view_takeover_blocks_agents_dispatches_window_input_and_yields_to_local_human()
     {
        use goat2_contracts::{
            LiveViewControlState, LiveViewController, LiveViewInputEvent, LiveViewInputText,
            LiveViewKeyAction, LiveViewMouseAction, LiveViewMouseButton, PreviewFrameSurface,
        };
        use goat2_host_screen::screen::live_control::{ControlAlive, ControlRevokedCallback};
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("driver.jsonl");
        let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [{"type": "text", "text": "ok"}],
                "structuredContent": {
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Draft",
                    "window_bounds": {"x": 10, "y": 20, "w": 600, "h": 400},
                    "screenshot_width": 600,
                    "screenshot_height": 400,
                    "tree_markdown": "- [0] AXWindow \"Draft\"\n  - [1] AXTextArea \"Editor\"",
                    "elements_complete": True,
                    "snapshot_id": "snap-live",
                    "elements": [
                        {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Draft", "frame": {"x": 10, "y": 20, "w": 600, "h": 400}},
                        {"element_index": 1, "element_token": "t1", "role": "AXTextArea", "label": "Editor", "editable": True, "frame": {"x": 20, "y": 30, "w": 300, "h": 200}}
                    ]
                },
                "isError": False
            }})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "desktop-live-control", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        let hub = engine.build_live_frames_hub();
        let tid = startup_ctx().thread;

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind admitted app");

        // Observe once to populate BoundWindow.window_bounds & elements.
        let obs_ctx = startup_ctx_from(ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 7,
            }),
            Some(
                json!({"id": "win-a", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
            ),
        ));
        engine
            .call(obs_ctx.clone(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe populates window bounds");

        let revoked = Arc::new(std::sync::Mutex::new(Vec::<LiveViewControlState>::new()));
        let revoked_sink = revoked.clone();
        let on_revoked: ControlRevokedCallback = Arc::new(move |st| {
            revoked_sink.lock().unwrap().push(st);
        });
        let taken = hub
            .take_control(
                77,
                ControlAlive::from(Arc::new(AtomicBool::new(true))),
                &tid,
                on_revoked,
            )
            .await
            .expect("take desktop live control");
        assert_eq!(taken.surface, PreviewFrameSurface::Desktop);
        assert_eq!(taken.controller, LiveViewController::You);
        assert_eq!(taken.viewport_width, Some(600));
        assert_eq!(taken.viewport_height, Some(400));

        // Rule 3: agent calls are immediately blocked `user_in_control`.
        let blocked = engine
            .call(obs_ctx.clone(), AppMethod::Click, json!({"x": 50, "y": 50}))
            .await
            .expect_err("agent click must be blocked during paired-person takeover");
        assert_eq!(blocked.code(), "user_in_control");

        // Phone input dispatches window-scoped click + text + key without self-pausing ScreenPause.
        hub.send_input(
            77,
            &tid,
            LiveViewInputEvent::Mouse {
                action: LiveViewMouseAction::Down,
                x: 80,
                y: 90,
                button: LiveViewMouseButton::Left,
                buttons: 1,
                click_count: 1,
                modifiers: 0,
            },
        )
        .await
        .expect("mouse down");
        hub.send_input(
            77,
            &tid,
            LiveViewInputEvent::Mouse {
                action: LiveViewMouseAction::Up,
                x: 80,
                y: 90,
                button: LiveViewMouseButton::Left,
                buttons: 0,
                click_count: 1,
                modifiers: 0,
            },
        )
        .await
        .expect("mouse up -> click");
        hub.send_input(
            77,
            &tid,
            LiveViewInputEvent::Text {
                text: LiveViewInputText::new("typed from phone").unwrap(),
            },
        )
        .await
        .expect("type_text");
        hub.send_input(
            77,
            &tid,
            LiveViewInputEvent::Key {
                action: LiveViewKeyAction::Down,
                key: "Enter".into(),
                code: "Enter".into(),
                key_code: Some(13),
                text: None,
                modifiers: 0,
            },
        )
        .await
        .expect("press_key");
        assert!(
            !engine.pause().is_paused(),
            "phone live-view input must not self-pause ScreenPause"
        );

        let lines: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        assert!(
            lines.iter().any(|e| {
                e["tool"] == "click"
                    && e["args"]["target"]["window_id"] == 7
                    && e["args"]["coordinate_space"] == "window_points"
            }),
            "expected window-scoped click in driver log: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|e| e["tool"] == "type_text" && e["args"]["text"] == "typed from phone"),
            "expected type_text in driver log"
        );
        assert!(
            lines
                .iter()
                .any(|e| e["tool"] == "press_key" && e["args"]["key"] == "return"),
            "expected press_key in driver log"
        );

        // P1-3 regression: mixed-case `com.apple.TextEdit` must NOT restart cua-driver or wipe
        // `elements_by_token`, so `Probe` over AXTextArea still returns `editable: true`.
        let probe_ack = hub
            .send_input(77, &tid, LiveViewInputEvent::Probe { x: 40, y: 40 })
            .await
            .expect("probe editable after live input");
        assert_eq!(probe_ack.editable, Some(true));

        // P1-5 regression: another thread attempting BindApp or pre-observe Click on the same
        // controlled PID/app is immediately refused `user_in_control`.
        let mut other_thread_ctx = ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 7,
            }),
            None,
        );
        other_thread_ctx.thread = ThreadId::new("other-thread");
        let cross_click = engine
            .call(
                other_thread_ctx.clone(),
                AppMethod::Click,
                json!({"x": 10, "y": 10}),
            )
            .await
            .expect_err("cross-thread pre-observe click on controlled PID must be blocked");
        assert_eq!(cross_click.code(), "user_in_control");
        let cross_launch = engine
            .call(
                other_thread_ctx.clone(),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.TextEdit"}),
            )
            .await
            .expect_err("cross-thread LaunchApp on controlled app must be blocked");
        assert_eq!(cross_launch.code(), "user_in_control");
        let cross_launch_camel = engine
            .call(
                other_thread_ctx,
                AppMethod::LaunchApp,
                json!({"bundleId": "com.apple.TextEdit"}),
            )
            .await
            .expect_err("cross-thread camelCase bundleId LaunchApp must be blocked");
        assert_eq!(cross_launch_camel.code(), "user_in_control");

        // Rule 4: local desktop human input pauses CUA and immediately revokes phone takeover.
        let now = now_ms() + 1_000;
        assert!(record_monitored_human_input(
            &engine.pause,
            &engine.cursor_phases,
            &engine.active_cursor_targets,
            &engine.active_until,
            &engine.live_control_state,
            MonitoredHumanEvent {
                now,
                at: now,
                kind: super::super::input_log::InputKind::Pointer,
            },
        ));
        assert!(engine.pause().is_paused());
        assert!(!engine.live_control_state.has_any_lease());
        {
            let notices = revoked.lock().unwrap();
            assert_eq!(notices.len(), 1);
            assert_eq!(notices[0].controller, LiveViewController::None);
        }

        // Rule 1: secure input blocks takeover even after resume.
        engine.pause().resume(now + 10);
        engine.secure_input_override.store(true, Ordering::SeqCst);
        let priv_err = hub
            .take_control(
                77,
                ControlAlive::from(Arc::new(AtomicBool::new(true))),
                &tid,
                Arc::new(|_| {}),
            )
            .await
            .expect_err("secure input must block desktop takeover");
        assert_eq!(priv_err.code, "private");

        // P1-4 regression: re-taking control after clearing secure input, then ending the turn
        // revokes the lease and refuses any further takeover.
        engine.secure_input_override.store(false, Ordering::SeqCst);
        hub.take_control(
            77,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &tid,
            Arc::new(|_| {}),
        )
        .await
        .expect("retake desktop control");
        assert!(engine.live_control_state.has_thread_lease(&tid));
        engine
            .on_turn_ended(tid.as_str(), 1, TurnEndReason::Stop)
            .await;
        assert!(!engine.live_control_state.has_thread_lease(&tid));
        let ended_err = hub
            .take_control(
                77,
                ControlAlive::from(Arc::new(AtomicBool::new(true))),
                &tid,
                Arc::new(|_| {}),
            )
            .await
            .expect_err("takeover after turn end must be refused");
        assert_eq!(ended_err.code, "stopped");
    }

    #[test]
    fn app_error_preserves_specific_static_guard_guidance_and_missing_codes() {
        // Missing static_text codes (`DF-402`)
        for (code, expected_substr) in [
            ("user_in_control", "live view"),
            ("deadline", "ran out of time"),
            ("unavailable", "temporarily unavailable"),
            ("not_run", "did not run"),
            ("downstream_failure", "driver reported a failure"),
            ("driver_refused", "alternative method"),
            ("elevated_window_restricted", "UIPI"),
            ("portal_consent_required", "portal"),
        ] {
            let err = app_error(&fail(code, "raw"));
            assert_eq!(err.code(), code);
            assert!(
                err.message().contains(expected_substr)
                    || err.next_step().unwrap_or("").contains(expected_substr),
                "{code}: msg={:?} next={:?}",
                err.message(),
                err.next_step()
            );
        }

        // Guard refusal preserves specific static message & next_step instead of generic "arguments are not valid"
        let mut chat_pt = fail("invalid_argument", "Use element numbers in KakaoTalk");
        chat_pt.detail = Some("chat_point_refused".into());
        chat_pt.public_message = Some(
            "Use observed element numbers in chat apps; pointer coordinates cannot be checked for a send button.",
        );
        let mapped = app_error(&chat_pt);
        assert!(mapped.message().contains("chat apps"));
        assert!(mapped.next_step().unwrap().contains("observe()"));
        assert_eq!(
            mapped.detail().map(|d| d.as_str()),
            Some("chat_point_refused")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unknown_driver_refusal_passes_through_while_tier1_hard_blocks_and_batch_preflight_rejects_atomically()
     {
        let dir = tempfile::Builder::new()
            .prefix("cua-w1a-e2e-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{"x":0,"y":0,"width":400,"height":300},
                "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXButton \"Pass\"\n  - [2] AXButton \"Hard\"\n  - [3] AXButton \"Partial\"\n  - [4] AXButton \"RpcErr\"\n  - [5] AXButton \"Busy\"",
                "elements_complete":True,"snapshot_id":"snap-w1a",
                "elements":[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":400,"h":300}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":"Pass","actions":["AXPress"],"frame":{"x":10,"y":10,"w":50,"h":20}},
                    {"element_index":2,"element_token":"t2","parent_index":0,"role":"AXButton","label":"Hard","actions":["AXPress"],"frame":{"x":70,"y":10,"w":50,"h":20}},
                    {"element_index":3,"element_token":"t3","parent_index":0,"role":"AXButton","label":"Partial","actions":["AXPress"],"frame":{"x":130,"y":10,"w":50,"h":20}},
                    {"element_index":4,"element_token":"t4","parent_index":0,"role":"AXButton","label":"RpcErr","actions":["AXPress"],"frame":{"x":190,"y":10,"w":50,"h":20}},
                    {"element_index":5,"element_token":"t5","parent_index":0,"role":"AXButton","label":"Busy","actions":["AXPress"],"frame":{"x":250,"y":10,"w":50,"h":20}}
                ]
            })})
            handled = True
        elif name == "click":
            if args.get("element_token") == "t1" or args.get("x") == 11:
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"future_unknown_code_xyz",
                    "retry_after_ms": 150,
                    "next_call": {"tool": "get_window_state", "arguments": {"pid": 42}}
                },"unknown operational refusal")})
                handled = True
            elif args.get("element_token") == "t2" or args.get("x") == 22:
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"accessibility_denied"
                },"TCC missing")})
                handled = True
            elif args.get("element_token") == "t3" or args.get("x") == 33:
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"partial",
                    "code":"interrupted"
                },"interrupted mid-click")})
                handled = True
            elif args.get("element_token") == "t4" or args.get("x") == 44:
                send({"jsonrpc":"2.0","id":req_id,"error":{
                    "code":-32000,
                    "message":"driver failed after posting click"
                }})
                handled = True
            elif args.get("element_token") == "t5" or args.get("x") == 55:
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"desktop_busy"
                },"lease busy")})
                handled = True
        elif name == "bring_to_front":
            assert "target" not in args, f"bring_to_front must not include target: {args}"
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","activated":True})})
            handled = True
        elif name == "verify_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"status":"satisfied"})})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "w1a-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");
        let obs = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe window bounds");
        let elems = obs.value["elements"].as_array().unwrap();
        let ref_pass = elems.iter().find(|e| e["index"] == 1).unwrap()["ref"].clone();
        let ref_hard = elems.iter().find(|e| e["index"] == 2).unwrap()["ref"].clone();
        let ref_partial = elems.iter().find(|e| e["index"] == 3).unwrap()["ref"].clone();

        // 1. Tier 2 unknown driver refusal -> non-fatal Ok(AppReply) Pass-Through!
        let pass = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": ref_pass}),
            )
            .await
            .expect("future_unknown_code_xyz must return non-fatal Pass-Through AppReply");
        assert_eq!(pass.effect, Effect::NotSent);
        assert_eq!(pass.value["category"], "refused");
        assert_eq!(pass.value["refusal"]["recoverable"], true);
        assert_eq!(pass.value["refusal"]["nothingSent"], true);
        assert_eq!(pass.value["refusal"]["effectStarted"], false);
        assert_eq!(pass.value["refusal"]["code"], "driver_refused");
        assert_eq!(
            pass.value["refusal"]["refusalCode"],
            "future_unknown_code_xyz"
        );
        assert_eq!(pass.value["refusal"]["retryAfterMs"], 150);
        assert_eq!(pass.value["refusal"]["nextCall"], "await app.observe()");

        // 2. Tier 1 OS TCC refusal -> Err(AppError) Hard-Block!
        let hard = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": ref_hard}),
            )
            .await
            .expect_err("accessibility_denied must Hard-Block");
        assert_eq!(hard.code(), "permission_denied");
        assert!(hard.nothing_sent());

        // 2b. `isError: true` + `effect: "partial"` (possible_commit == true) MUST return
        //     Err(AppError) with Effect::Unknown (NEVER Pass-Through / nothingSent: true)!
        let partial_err = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": ref_partial}),
            )
            .await
            .expect_err("isError: true + effect: partial must never pass through as NotSent");
        assert_eq!(partial_err.code(), "downstream_failure");
        assert_eq!(partial_err.effect(), Effect::Unknown);
        assert!(!partial_err.nothing_sent());

        // Re-observe after an Effect::Unknown click so subsequent elementRef calls stay fresh
        // across both macOS and Linux (window_points are macOS-only).
        let obs2 = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("re-observe before -32000 click");
        let ref_rpc_err = obs2.value["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["index"] == 4)
            .unwrap()["ref"]
            .clone();

        // 2c. JSON-RPC `-32000` error envelope MUST return Err(AppError) with Effect::Unknown!
        let rpc_err = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": ref_rpc_err}),
            )
            .await
            .expect_err("JSON-RPC -32000 error must never pass through as NotSent");
        assert!(
            matches!(rpc_err.code(), "unknown_outcome" | "downstream_failure"),
            "unexpected code for JSON-RPC -32000 error: {}",
            rpc_err.code()
        );
        assert_eq!(rpc_err.effect(), Effect::Unknown);
        assert!(!rpc_err.nothing_sent());

        // Direct unit check on `can_pass_through_refusal` for JSON-RPC -32000 + status: not_started.
        let rpc_env = json!({
            "jsonrpc": "2.0",
            "id": 44,
            "error": {
                "code": -32000,
                "message": "driver failed after posting click",
                "data": {"safety": {"possibleCommit": true}}
            }
        });
        let rpc_screen_err = driver_error(&rpc_env, Some("click"), None).unwrap();
        assert!(rpc_screen_err.effect_started);
        assert!(!can_pass_through_refusal(
            "click",
            &rpc_env,
            &json!({}),
            &rpc_screen_err
        ));
        let not_started_env = json!({"status": "not_started", "error": {"message": "pipe closed"}});
        let not_started_err = driver_error(&not_started_env, Some("click"), None).unwrap();
        assert_eq!(not_started_err.code, "unavailable");
        assert!(!can_pass_through_refusal(
            "click",
            &not_started_env,
            &json!({}),
            &not_started_err
        ));

        // 2d. `unavailable` (e.g. desktop_busy / transport not_started) MUST return Err(AppError),
        //     never Tier 2 Pass-Through RefusedResult!
        let obs3 = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("re-observe before desktop_busy click");
        let elems3 = obs3.value["elements"].as_array().unwrap();
        let ref_pass = elems3.iter().find(|e| e["index"] == 1).unwrap()["ref"].clone();
        let ref_busy = elems3.iter().find(|e| e["index"] == 5).unwrap()["ref"].clone();
        let busy_err = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef": ref_busy}),
            )
            .await
            .expect_err("unavailable must return Err(AppError), not PassThroughRefusal");
        assert_eq!(busy_err.code(), "unavailable");
        assert!(busy_err.nothing_sent());

        // 3. `bring_to_front` enforces `wants_foreground` gate (`DF-601`).
        let front_err = engine
            .call(bound_ctx(), AppMethod::BringToFront, json!({}))
            .await
            .expect_err("bring_to_front without foreground approval must be refused");
        assert_eq!(front_err.code(), "foreground_not_approved");

        // 4. `AppMethod::VerifyState` with condition routes to `verify_state` (`DF-607`).
        let verified = engine
            .call(
                bound_ctx(),
                AppMethod::VerifyState,
                json!({"role": "AXStaticText", "value": "12", "timeoutMs": 500}),
            )
            .await
            .expect("verifyState with condition ok");
        assert_eq!(verified.value["met"], true);
        assert_eq!(verified.value["category"], "confirmed");

        // 5. `preflight_batch` atomically rejects `[click, press(ctrl+v)]` before dispatch (`DF-604`, `WL-406`).
        let mut ctx1 = bound_ctx();
        ctx1.call_id = 101;
        let mut ctx2 = bound_ctx();
        ctx2.call_id = 102;
        let refused_batch = engine
            .preflight_batch(&[
                (ctx1, AppMethod::Click, json!({"elementRef": ref_pass})),
                (ctx2, AppMethod::PressKey, json!({"key": "ctrl+v"})),
            ])
            .await
            .expect("batch containing ctrl+v must be atomically rejected by preflight_batch");
        assert_eq!(refused_batch.len(), 2);
        assert_eq!(refused_batch[0].0, 101);
        assert_eq!(refused_batch[0].1.code(), "not_run");
        assert_eq!(refused_batch[1].0, 102);
        assert_eq!(refused_batch[1].1.code(), "permission_denied");
        assert_eq!(
            refused_batch[1].1.detail().map(|d| d.as_str()),
            Some("clipboard_paste_blocked")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn evidence_pipeline_wires_window_tracker_other_windows_close_guard_confirm_by_tree_and_stale_targets()
     {
        let dir = tempfile::Builder::new()
            .prefix("cua-evidence-df205-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        state_reads = globals().get("_state_reads", 0)
        win_reads = globals().get("_win_reads", 0)
        if name == "list_windows":
            win_reads += 1
            globals()["_win_reads"] = win_reads
            # Initial bind sees window 7 and sibling window 8 (for obs.otherWindows).
            # After click/verify, window 9 opens so CellWindowTracker / verify report it.
            windows = [
                {"window_id": 7, "pid": 42, "title": "Doc", "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}, "is_on_screen": True, "layer": 0},
                {"window_id": 8, "pid": 42, "title": "Inspector", "bounds": {"x": 420, "y": 0, "width": 200, "height": 300}, "is_on_screen": True, "layer": 0}
            ]
            auth_ids = [7, 8]
            if win_reads >= 2:
                windows.append({"window_id": 9, "pid": 42, "title": "Popup", "bounds": {"x": 100, "y": 100, "width": 240, "height": 180}, "is_on_screen": True, "layer": 0})
                auth_ids.append(9)
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "enumeration_complete": True,
                "authoritative_window_ids": auth_ids,
                "windows": windows
            })})
            handled = True
        elif name == "get_window_state":
            state_reads += 1
            globals()["_state_reads"] = state_reads
            label_after = "Apply" if state_reads == 1 else "Applied"
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{"x":0,"y":0,"width":400,"height":300},
                "tree_markdown":f"- [0] AXWindow \"Doc\"\n  - [1] AXButton \"{label_after}\"\n  - [2] AXButton \"Close\"",
                "elements_complete":True,"snapshot_id":f"snap-{state_reads}",
                "elements":[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":400,"h":300}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":label_after,"actions":["AXPress"],"frame":{"x":10,"y":10,"w":60,"h":24}},
                    {"element_index":2,"element_token":"t2","parent_index":0,"role":"AXButton","label":"Close","actions":["AXPress"],"frame":{"x":80,"y":10,"w":60,"h":24}}
                ]
            })})
            handled = True
        elif name == "click":
            tok = args.get("element_token")
            if tok == "t1":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"suspected_noop"})})
                handled = True
            elif tok == "t2":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                    "effect":"confirmed",
                    "hit":{"role":"AXButton","name":"close button"}
                })})
                handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "evidence-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());

        let mut bind_c = startup_ctx();
        bind_c.cell_id = "cell-ev".into();
        wait_fake_driver_startup(
            &log,
            engine.call(
                bind_c,
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        let mut obs_c = bound_ctx();
        obs_c.cell_id = "cell-ev".into();
        let obs = engine
            .call(obs_c, AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        // known_windows from bind populates obs.otherWindows.
        let other = obs.value["otherWindows"]
            .as_array()
            .expect("otherWindows populated from CellWindowTracker/bound_windows");
        assert_eq!(other.len(), 1);
        assert_eq!(other[0]["window_id"], 8);
        assert_eq!(other[0]["title"], "Inspector");

        let elems = obs.value["elements"].as_array().unwrap();
        let ref_apply = elems.iter().find(|e| e["index"] == 1).unwrap()["ref"].clone();
        let ref_close = elems.iter().find(|e| e["index"] == 2).unwrap()["ref"].clone();

        // 1. confirm_by_tree promotes suspected_noop -> confirmed when tree changed, and verify: true reports opened window 9.
        let mut click_c = bound_ctx();
        click_c.cell_id = "cell-ev".into();
        click_c.deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let apply = engine
            .call(
                click_c,
                AppMethod::Click,
                json!({"elementRef": ref_apply, "verify": true}),
            )
            .await
            .expect("apply click");
        assert_eq!(apply.value["category"], "confirmed");
        let evs = apply.value["evidence"].as_array().unwrap();
        assert!(
            evs.iter().any(|e| e
                .as_str()
                .is_some_and(|s| s.starts_with("observed:tree_changed:"))),
            "confirm_by_tree evidence missing: {evs:?}"
        );
        assert_eq!(apply.value["windows"]["opened"][0]["window_id"], 9);

        // 2. Unverified close button hit is demoted by without_unproven_close to unverifiable.
        let mut close_c = bound_ctx();
        close_c.cell_id = "cell-ev".into();
        let close = engine
            .call(close_c, AppMethod::Click, json!({"elementRef": ref_close}))
            .await
            .expect("close click");
        assert_eq!(close.value["category"], "unverifiable");
        assert_eq!(close.effect, Effect::Unknown);

        // 3. finish_cell_windows finishes the cell tracker and reports windowsOpened.
        let finished = engine
            .finish_cell_windows(&ThreadId::new("thread-a"), "cell-ev", false, None)
            .await
            .expect("finish_cell_windows");
        assert!(
            finished
                .windows_opened
                .as_ref()
                .is_some_and(|w| w.iter().any(|x| x["window_id"] == 9)),
            "expected window 9 in finished cell outcome: {finished:?}"
        );

        // 4. StaleTargets tracks dropped bindings on turn end and gives stale_reference.
        engine
            .on_turn_ended("thread-a", 1, TurnEndReason::Stop)
            .await;
        {
            let inner = engine.inner.lock().await;
            let step = inner
                .stale_targets
                .get(&ThreadId::new("thread-a"))
                .and_then(|st| st.stale_target_step_for(None, "t1", None))
                .expect("StaleTargets must record turn_ended drop");
            assert!(step.contains("earlier turn"), "{step}");
            assert!(step.contains("com.apple.TextEdit"), "{step}");
        }
        // Clear bindings as a new turn would, then verify bound_window consults StaleTargets.
        engine.inner.lock().await.bindings.clear();
        let stale_err = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect_err("stale target must be refused");
        assert_eq!(stale_err.code(), "stale_reference");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn list_windows_deduplicates_list_apps_and_marks_held_windows() {
        let dir = tempfile::Builder::new()
            .prefix("cua-list-dedup-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "list_apps":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "apps":[
                    {"pid": 42, "name": "TextEdit", "bundle_id": "com.apple.TextEdit"},
                    {"pid": 99, "name": "Notes", "bundle_id": "com.apple.Notes"}
                ]
            })})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "windows":[
                    {"window_id": 7, "pid": 42, "title": "Doc"},
                    {"window_id": 11, "pid": 99, "title": "Note"}
                ]
            })})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "list-dedup-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        // Thread "holder" holds a lease on com.apple.TextEdit (different pid 100 so only app-key match finds pid 42!).
        {
            let mut inner = engine.inner.lock().await;
            inner.leases.record_use(
                &ThreadId::new("holder"),
                &AppNeed::App {
                    pid: 100,
                    window_id: 1,
                    app: Some("com.apple.TextEdit".into()),
                },
                now_ms(),
            );
        }

        // First list_apps caches app rows; subsequent list_windows reuses them without a second list_apps RPC.
        let mut c1 = startup_ctx();
        c1.thread = ThreadId::new("caller");
        wait_fake_driver_startup(&log, engine.call(c1, AppMethod::ListApps, json!({})))
            .await
            .expect("list_apps");

        let mut c2 = ctx(None, None);
        c2.thread = ThreadId::new("caller");
        let win = engine
            .call(c2, AppMethod::ListWindows, json!({}))
            .await
            .expect("list_windows");
        let rows = win.value["windows"].as_array().unwrap();
        assert_eq!(
            rows[0]["inUse"], true,
            "pid 42 must be marked inUse via app listing"
        );
        assert_eq!(rows[0]["holderThreadId"], "holder");
        assert!(rows[1].get("inUse").is_none());
        assert!(win.value.get("holdersUnknown").is_none());

        let list_apps_count = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter(|line| {
                serde_json::from_str::<Value>(line)
                    .ok()
                    .and_then(|v| {
                        v.get("tool")
                            .and_then(Value::as_str)
                            .map(|s| s == "list_apps")
                    })
                    .unwrap_or(false)
            })
            .count();
        assert_eq!(
            list_apps_count, 1,
            "list_windows must reuse cached list_apps instead of firing a duplicate RPC"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn escape_tap_transition_restarts_driver_and_person_stop_triggers_during_pending_approval()
     {
        let dir = tempfile::Builder::new()
            .prefix("cua-df705-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, "");
        let exe = write_fake_mcp_executable(dir.path(), "df705-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        // Leave `desk.answer = None` so `approved()` opens a pending approval and returns `app_needs_approval`.
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());

        // On non-macOS, host_escape_tap_available reflects real hook capability (false), not blind true.
        #[cfg(not(target_os = "macos"))]
        assert!(
            !CuaAppEngine::host_escape_tap_available(),
            "non-macOS host_escape_tap_available must not blindly return true"
        );

        // Transition false -> true sets restart_driver so the driver rebinds the Esc tap.
        engine.update_escape_tap_available(false);
        engine
            .restart_driver
            .store(false, std::sync::atomic::Ordering::SeqCst);
        engine.update_escape_tap_available(true);
        assert!(
            engine
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst),
            "false -> true escape_tap_available transition must arm restart_driver"
        );
        // Repeating true -> true does not re-arm restart_driver.
        engine
            .restart_driver
            .store(false, std::sync::atomic::Ordering::SeqCst);
        engine.update_escape_tap_available(true);
        assert!(
            !engine
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
        );

        // Open a pending approval (with no active session or lease yet) and verify personStop triggers emergency stop.
        let err = engine
            .call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            )
            .await
            .expect_err("unapproved app must ask for approval");
        assert_eq!(err.code(), "app_needs_approval");
        assert_eq!(
            engine
                .pending_approval_count
                .load(std::sync::atomic::Ordering::Acquire),
            1
        );

        let callbacks = engine.build_driver_callbacks();
        callbacks
            .on_emergency_stop
            .expect("on_emergency_stop callback")(EMERGENCY_STOP_ESC_REASON.to_owned());
        assert!(
            engine.is_emergency_stopped(),
            "personStop must trigger emergency stop while an approval prompt is pending"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn embedded_daemon_wires_emergency_stop_human_input_callbacks_and_cross_os_readiness() {
        let dir = tempfile::Builder::new()
            .prefix("cua-emb-cb-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("daemon-calls.jsonl");
        let extra = r#"
        if name == "check_permissions":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "accessibility": True,
                "screen_recording": True,
                "source": {"attribution": "host", "embedded": True, "pid": os.getpid(), "responsible_pid": os.getpid()}
            })})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "emb-cb-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch.clone()), desk.clone())
            .with_transport_override(DriverTransport::EmbeddedDaemon);

        // Cross-OS readiness must NOT return "macOS for now" when a direct transport is configured.
        let readiness = engine.readiness(&ThreadId::new("thread-a")).await;
        if let AppReadiness::NotReady { next_step, .. } = &readiness {
            assert!(
                !next_step.contains("macOS for now"),
                "configured cross-OS transport must not hit macOS-for-now hard-refusal: {readiness:?}"
            );
        }
        #[cfg(not(target_os = "macos"))]
        {
            let preflight =
                super::super::permissions::probe_platform_preflight(Some(&launch.executable), None);
            if preflight.has_blocking() {
                assert!(
                    matches!(readiness, AppReadiness::NotReady { .. }),
                    "blocking cross-OS preflight must fail closed: {readiness:?}"
                );
            } else {
                assert_eq!(readiness, AppReadiness::Ready);
            }
        }

        // Start EmbeddedDaemon via bind_app and verify EmbeddedDaemon callbacks are wired.
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind over EmbeddedDaemon");
        assert_eq!(
            engine
                .inner
                .lock()
                .await
                .driver
                .as_ref()
                .map(CuaDriver::transport),
            Some(DriverTransport::EmbeddedDaemon)
        );
        // Active session is touched on bind; EmbeddedDaemon emergency-stop callback must trigger immediately.
        assert!(engine.trigger_embedded_daemon_emergency_stop("person_esc"));
        assert!(
            engine.is_emergency_stopped(),
            "EmbeddedDaemon emergency-stop callback must trigger host-wide emergency stop"
        );
        assert!(engine.resume_from_emergency_stop());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn engine_wires_strict_input_guards_hold_ms_and_replace_forwarding() {
        let dir = tempfile::Builder::new()
            .prefix("cua-df307-df411-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "press_key":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed"})})
            handled = True
        elif name == "type_text":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed"})})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "df307-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        // Strict input guards block paste by default; disabling strict_input_guards allows it.
        let blocked = engine
            .call(
                bound_ctx(),
                AppMethod::PressKey,
                json!({"key": "v", "modifiers": ["ctrl"]}),
            )
            .await
            .expect_err("strict guards must block ctrl+v");
        assert_eq!(blocked.code(), "permission_denied");

        engine.set_strict_input_guards(false);
        engine
            .call(
                bound_ctx(),
                AppMethod::PressKey,
                json!({"key": "v", "modifiers": ["ctrl"]}),
            )
            .await
            .expect("disabling strict_input_guards allows ctrl+v");

        // holdMs -> duration_ms and type_text replace: true forward cleanly to the driver.
        engine
            .call(
                bound_ctx(),
                AppMethod::PressKey,
                json!({"key": "a", "holdMs": 180}),
            )
            .await
            .expect("holdMs forwarded");
        engine
            .call(
                bound_ctx(),
                AppMethod::TypeText,
                json!({"text": "replaced", "replace": true}),
            )
            .await
            .expect("replace forwarded");

        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect();
        assert!(
            logged
                .iter()
                .any(|e| e["tool"] == "press_key" && e["args"]["duration_ms"] == 180),
            "expected duration_ms=180 in driver log: {logged:?}"
        );
        assert!(
            logged
                .iter()
                .any(|e| e["tool"] == "type_text" && e["args"]["replace"] == true),
            "expected replace=true in driver log: {logged:?}"
        );
    }

    #[tokio::test]
    async fn unbound_refused_call_never_leaks_untrusted_args_bundle_id_into_audit_jsonl() {
        struct FileAuditDesk {
            log: std::sync::Mutex<super::super::audit_log::AuditLog>,
        }
        #[async_trait]
        impl ApprovalDesk for FileAuditDesk {
            async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
                Ok(())
            }
            async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
                None
            }
            fn audit(&self, record: &super::super::audit_log::Record) -> std::io::Result<()> {
                self.log.lock().unwrap().append(record)
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let audit_log = super::super::audit_log::AuditLog::open(dir.path()).unwrap();
        let desk = Arc::new(FileAuditDesk {
            log: std::sync::Mutex::new(audit_log),
        });
        let engine = CuaAppEngine::new(None, None, desk);

        let err = engine
            .call(
                ctx(None, None),
                AppMethod::BindApp,
                json!({
                    "bundle_id": "SECRET-CANARY-123",
                    "bundleId": "SECRET-CANARY-123",
                    "app_id": "SECRET-CANARY-123",
                    "window_id": 999
                }),
            )
            .await
            .expect_err("unbound call without driver must be refused");
        assert_eq!(err.code(), "computer_use_driver_missing");

        let audit_path = dir.path().join("computer-audit.jsonl");
        let raw = std::fs::read_to_string(&audit_path).expect("computer-audit.jsonl exists");
        assert!(
            !raw.contains("SECRET-CANARY-123"),
            "untrusted caller args.bundle_id must NEVER leak into computer-audit.jsonl: {raw}"
        );
        for line in raw.lines() {
            let rec: Value = serde_json::from_str(line).unwrap();
            assert!(
                rec["bundle"].is_null(),
                "unbound refused call must not attribute caller bundle_id: {rec}"
            );
            assert!(
                rec["window"].is_null(),
                "unbound refused call must not attribute caller window_id: {rec}"
            );
        }
    }

    #[test]
    fn non_macos_readiness_fails_closed_on_invalid_executable_or_blocking_preflight() {
        let dir = tempfile::tempdir().unwrap();
        let clean = super::super::permissions::PlatformPreflightDiagnostics::default();

        // Missing path and directory path both fail closed as driver_missing.
        assert!(matches!(
            evaluate_non_macos_readiness(None, &clean),
            AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                ..
            }
        ));
        assert!(matches!(
            evaluate_non_macos_readiness(Some(&dir.path().join("missing-driver")), &clean),
            AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                ..
            }
        ));
        assert!(matches!(
            evaluate_non_macos_readiness(Some(dir.path()), &clean),
            AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                ..
            }
        ));

        // Non-executable regular file fails closed on Unix.
        let non_exec = dir.path().join("not-executable");
        std::fs::write(&non_exec, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(matches!(
                evaluate_non_macos_readiness(Some(&non_exec), &clean),
                AppReadiness::NotReady {
                    code: "computer_use_driver_missing",
                    ..
                }
            ));
        }

        // Valid executable file with blocking display preflight fails closed as unavailable.
        let exec = dir.path().join("driver-bin");
        std::fs::write(&exec, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exec, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut no_display = super::super::permissions::PlatformPreflightDiagnostics::default();
        no_display
            .blocking_issues
            .push("No graphical Linux display session detected".into());
        assert!(matches!(
            evaluate_non_macos_readiness(Some(&exec), &no_display),
            AppReadiness::NotReady {
                code: "computer_use_unavailable",
                ..
            }
        ));

        // Missing Windows sibling UIA helper fails closed as driver_missing.
        let mut missing_uia = super::super::permissions::PlatformPreflightDiagnostics::default();
        missing_uia
            .blocking_issues
            .push("Missing sibling Windows UI Automation helper cua-driver-uia.exe.".into());
        assert!(matches!(
            evaluate_non_macos_readiness(Some(&exec), &missing_uia),
            AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                ..
            }
        ));

        // Valid executable + clean preflight is Ready.
        assert_eq!(
            evaluate_non_macos_readiness(Some(&exec), &clean),
            AppReadiness::Ready
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn macos_readiness_reprobes_after_ready_for_expires_even_with_running_driver() {
        let dir = tempfile::Builder::new()
            .prefix("cua-macos-reprobe-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "check_permissions":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "accessibility": False,
                "screen_recording": False,
                "source": {"attribution": "host", "embedded": True, "pid": os.getpid(), "responsible_pid": os.getpid()}
            })})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "reprobe-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), desk);

        // Start a healthy running driver first.
        wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
        )
        .await
        .expect("start driver");
        assert!(
            engine
                .inner
                .lock()
                .await
                .driver
                .as_ref()
                .is_some_and(|d| !d.is_connection_lost()),
            "driver must be running and healthy"
        );

        // Seed an expired Ready cache entry (past READY_FOR).
        let expired = std::time::Instant::now()
            .checked_sub(READY_FOR + Duration::from_secs(1))
            .expect("instant subtraction");
        *engine.ready.lock().unwrap() = Some((expired, AppReadiness::Ready));

        // Readiness MUST re-probe instead of indefinitely reusing cached Ready.
        let readiness = engine.readiness(&ThreadId::new("thread-a")).await;
        assert!(
            matches!(readiness, AppReadiness::NotReady { .. }),
            "expired READY_FOR on macOS must re-probe TCC grants even with a running driver, got {readiness:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn embedded_daemon_emergency_stop_fails_closed_without_callbacks_and_handles_non_input_person_stop()
     {
        let dir = tempfile::Builder::new()
            .prefix("cua-emb-p14-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("daemon-calls.jsonl");
        let extra = r#"
        if name == "list_apps":
            if os.environ.get("STOP_ON_LIST_APPS") == "1" or os.path.exists(LOG_PATH + ".stop_list"):
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"apps": [], "personStop": "person_esc"})})
                handled = True
        elif name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "elements": [],
                "window": {"window_id": 7, "pid": 42, "title": "Doc"},
                "personStop": "person_esc"
            })})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "emb-p14-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), desk.clone())
            .with_transport_override(DriverTransport::EmbeddedDaemon);

        // 1. With embedded_callbacks == None and engine completely idle, trigger returns false.
        assert!(engine.embedded_callbacks.lock().unwrap().is_none());
        assert!(!engine.trigger_embedded_daemon_emergency_stop("person_esc"));
        assert!(!engine.is_emergency_stopped());

        // 2. With embedded_callbacks == None and a pending approval active, emergency stop MUST
        //    fail closed via stop_handle()!
        let err = engine
            .call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            )
            .await
            .expect_err("unapproved bind opens pending approval");
        assert_eq!(err.code(), "app_needs_approval");
        *engine.embedded_callbacks.lock().unwrap() = None;
        assert!(
            engine.trigger_embedded_daemon_emergency_stop("person_esc"),
            "emergency stop must fail closed via stop_handle() even when embedded_callbacks is None"
        );
        assert!(engine.is_emergency_stopped());
        assert!(engine.resume_from_emergency_stop());

        // 3. Non-send_input EmbeddedDaemon RPCs (list_apps and observe/get_window_state) returning
        //    personStop in structuredContent with isError == false MUST fail closed and trigger
        //    host-wide emergency stop!
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind over EmbeddedDaemon");

        // Trigger personStop with isError == false on observe (GetWindowState).
        let obs_err = engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect_err("observe reply carrying personStop with isError=false must fail closed");
        assert!(
            matches!(
                obs_err.code(),
                "stopped_by_person" | "computer_use_emergency_stopped"
            ),
            "expected stop error code on observe personStop, got {}",
            obs_err.code()
        );
        assert!(
            engine.is_emergency_stopped(),
            "observe personStop must activate host-wide emergency stop"
        );
        assert!(engine.resume_from_emergency_stop());

        // Trigger personStop with isError == false on list_apps.
        std::fs::write(format!("{}.stop_list", log.display()), b"1").unwrap();
        let list_err = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .expect_err("list_apps reply carrying personStop with isError=false must fail closed");
        assert!(
            matches!(
                list_err.code(),
                "stopped_by_person" | "computer_use_emergency_stopped"
            ),
            "expected stop error code on list_apps personStop, got {}",
            list_err.code()
        );
        assert!(
            engine.is_emergency_stopped(),
            "list_apps personStop must activate host-wide emergency stop"
        );

        // Verify driver_error directly treats structuredContent.personStop with isError=false as
        // a hard stopped_by_person error.
        let env = json!({
            "status": "settled",
            "result": {
                "isError": false,
                "structuredContent": {
                    "apps": [],
                    "personStop": "person_esc"
                }
            }
        });
        let derr = driver_error(&env, Some("list_apps"), None)
            .expect("driver_error must treat personStop with isError=false as hard stop");
        assert_eq!(derr.code, "stopped_by_person");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observe_screenshot_blacks_out_secure_field_pixels_at_retina_2x_and_jpeg_downscale() {
        use base64::Engine as _;
        let dir = tempfile::Builder::new()
            .prefix("cua-redact-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let mode_file = dir.path().join("mode");
        std::fs::write(&mode_file, "png2x").unwrap();

        // 2x Retina PNG (200x160 px for a 100x80 pt window at screen origin (100, 50)).
        let mut rgba = vec![0u8; 200 * 160 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[230, 210, 190, 255]);
        }
        let png_bytes =
            super::super::private_mode::encode_png_rgba(200, 160, &rgba).expect("encode test png");
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

        // 1.5x downscaled JPEG (150x120 px for the same 100x80 pt window).
        let mut rgb = vec![0u8; 150 * 120 * 3];
        for px in rgb.chunks_exact_mut(3) {
            px.copy_from_slice(&[220, 40, 40]);
        }
        let jpeg_bytes =
            super::super::private_mode::encode_jpeg_rgb(150, 120, &rgb).expect("encode test jpeg");
        let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);

        // Corrupt PNG: valid 24-byte IHDR header (200x160) so driver::image_size succeeds,
        // followed by corrupt IDAT payload so pixel redaction MUST fail closed.
        let mut corrupt_png = png_bytes[..33].to_vec();
        corrupt_png.extend_from_slice(b"\x00\x00\x00\x04IDATbad!\x00\x00\x00\x00");
        let corrupt_b64 = base64::engine::general_purpose::STANDARD.encode(&corrupt_png);

        let extra = format!(
            r#"
        if name == "get_window_state":
            mode = open({mode_path:?}).read().strip()
            if args.get("include_screenshot"):
                if mode == "png2x":
                    send({{"jsonrpc":"2.0","id":req_id,"result":{{
                        "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/png","data":{png_b64:?}}}],
                        "structuredContent":{{
                            "pid":42,"window_id":7,"window_title":"Vault Form","snapshot_id":"snap-r1",
                            "window_bounds":{{"x":100,"y":50,"width":100,"height":80}},
                            "screenshot_width":200,"screenshot_height":160,"screenshot_scale":2.0
                        }},
                        "isError":False
                    }}}})
                elif mode == "jpeg15x":
                    send({{"jsonrpc":"2.0","id":req_id,"result":{{
                        "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/jpeg","data":{jpeg_b64:?}}}],
                        "structuredContent":{{
                            "pid":42,"window_id":7,"window_title":"Vault Form","snapshot_id":"snap-r1",
                            "window_bounds":{{"x":100,"y":50,"width":100,"height":80}},
                            "screenshot_width":150,"screenshot_height":120,"screenshot_scale":2.0
                        }},
                        "isError":False
                    }}}})
                elif mode == "corrupt":
                    send({{"jsonrpc":"2.0","id":req_id,"result":{{
                        "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/png","data":{corrupt_b64:?}}}],
                        "structuredContent":{{
                            "pid":42,"window_id":7,"window_title":"Vault Form","snapshot_id":"snap-r1",
                            "window_bounds":{{"x":100,"y":50,"width":100,"height":80}},
                            "screenshot_width":200,"screenshot_height":160,"screenshot_scale":2.0
                        }},
                        "isError":False
                    }}}})
            else:
                focused_pw = (mode == "focused_password")
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                    "pid":42,"window_id":7,"window_title":"Vault Form",
                    "window_bounds":{{"x":100,"y":50,"width":100,"height":80}},
                    "tree_markdown":"- [0] AXWindow \"Vault Form\"\n  - [1] AXSecureTextField \"Secret\"\n  - [2] AXTextField \"Note\"",
                    "elements_complete":True,"snapshot_id":"snap-r1",
                    "elements":[
                        {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Vault Form","frame":{{"x":100,"y":50,"w":100,"h":80}}}},
                        {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXSecureTextField","is_password":True,"focused":focused_pw,"label":"Secret","value":"hunter2","frame":{{"x":120,"y":70,"w":20,"h":10}}}},
                        {{"element_index":2,"element_token":"t2","parent_index":0,"role":"AXTextField","label":"Note","value":"hello","frame":{{"x":105,"y":55,"w":40,"h":10}}}}
                    ]
                }})}})
            handled = True
"#,
            mode_path = mode_file.display().to_string(),
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "redact-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let _bound = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");
        let make_ctx = |call_id: u64| {
            let mut ctx = bound_ctx();
            ctx.call_id = call_id;
            ctx
        };

        // 1. Observe tree: learns unfocused AXSecureTextField at screen (120, 70, 20, 10)
        //    -> window-local (20, 20, 20, 10).
        let obs = engine
            .call(make_ctx(2), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        assert!(obs.image.is_none());

        // 2. Screenshot (2x Retina PNG): window-local (20,20,20,10) -> pixels [40..80) x [40..60),
        //    expanded by DEFAULT_REDACT_MARGIN_PX (4) -> [36..84) x [36..64).
        let png_reply = engine
            .call(make_ctx(3), AppMethod::Screenshot, json!({}))
            .await
            .expect("2x png screenshot must succeed with pixel redaction");
        assert_eq!(
            png_reply.value["redactRects"].as_array().map(Vec::len),
            Some(1)
        );
        let png_img = png_reply.image.expect("redacted png AppImage");
        assert_eq!(png_img.mime_type, "image/png");
        let (pw, ph, pixels) = super::super::private_mode::decode_png_rgba(&png_img.bytes)
            .expect("decode redacted png");
        assert_eq!((pw, ph), (200, 160));
        for y in 36..64 {
            for x in 36..84 {
                let idx = ((y * pw + x) * 4) as usize;
                assert_eq!(
                    &pixels[idx..idx + 4],
                    &[0, 0, 0, 255],
                    "Retina 2x PNG pixel ({x},{y}) inside secret field must be opaque black"
                );
            }
        }
        // Outside margin must remain untouched.
        assert_eq!(
            &pixels[(10 * 200 + 10) * 4..(10 * 200 + 10) * 4 + 4],
            &[230, 210, 190, 255]
        );
        assert_eq!(
            &pixels[(50 * 200 + 35) * 4..(50 * 200 + 35) * 4 + 4],
            &[230, 210, 190, 255]
        );

        // 3. Screenshot (1.5x downscaled JPEG): window-local (20,20,20,10) -> pixels [30..60) x [30..45).
        std::fs::write(&mode_file, "jpeg15x").unwrap();
        let jpeg_reply = engine
            .call(make_ctx(4), AppMethod::Screenshot, json!({}))
            .await
            .expect("1.5x jpeg screenshot must succeed with pixel redaction");
        let jpeg_img = jpeg_reply.image.expect("redacted jpeg AppImage");
        assert_eq!(jpeg_img.mime_type, "image/jpeg");
        let (jw, jh, jpixels) = super::super::private_mode::decode_jpeg_rgb(&jpeg_img.bytes)
            .expect("decode redacted jpeg");
        assert_eq!((jw, jh), (150, 120));
        for y in 30..45 {
            for x in 30..60 {
                let idx = ((y * jw + x) * 3) as usize;
                assert_eq!(
                    (jpixels[idx], jpixels[idx + 1], jpixels[idx + 2]),
                    (0, 0, 0),
                    "Downscaled 1.5x JPEG pixel ({x},{y}) inside secret field must be pure black"
                );
            }
        }
        assert!(
            jpixels[(8 * 150 + 8) * 3] >= 180,
            "surrounding JPEG pixels must stay intact"
        );

        // 4. cached_zoom on a window with known secure fields MUST fail closed rather than
        //    returning an unredacted crop from the driver's raw backing frame.
        let zoom_err = engine
            .call(
                make_ctx(9),
                AppMethod::Screenshot,
                json!({"cached_zoom": true, "x1": 10, "y1": 10, "x2": 50, "y2": 50}),
            )
            .await
            .expect_err("cached_zoom over secure window must fail closed");
        assert_eq!(zoom_err.code(), "secure_input_active");
        assert_eq!(
            zoom_err.detail().map(|d| d.as_str()),
            Some("redaction_failed")
        );

        // 5. Fail-closed on corrupt image payload when redact_rects is non-empty:
        //    image MUST be dropped with structured secure_input_active / redaction_failed refusal.
        std::fs::write(&mode_file, "corrupt").unwrap();
        let err = engine
            .call(make_ctx(5), AppMethod::Screenshot, json!({}))
            .await
            .expect_err("corrupt image with non-empty redact_rects must fail closed");
        assert_eq!(err.code(), "secure_input_active");
        assert_eq!(
            err.detail().map(|d| d.as_str()),
            Some("redaction_failed"),
            "structured refusal detail must report redaction_failed, got {:?}",
            err.detail()
        );
        assert!(
            err.message().contains("redaction_failed"),
            "{}",
            err.message()
        );

        // 5. Cross-OS helper secure-input signal blocks screenshot even when macOS HIToolbox is off.
        std::fs::write(&mode_file, "png2x").unwrap();
        engine.set_helper_secure_input_active(true);
        let helper_err = engine
            .call(make_ctx(6), AppMethod::Screenshot, json!({}))
            .await
            .expect_err("helper secure_input signal must block screenshot cross-platform");
        assert_eq!(helper_err.code(), "secure_input_active");
        engine.set_helper_secure_input_active(false);

        // 6. Focused password field (is_password: true, focused: true) blocks screenshot cross-platform.
        std::fs::write(&mode_file, "focused_password").unwrap();
        let _ = engine
            .call(make_ctx(7), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe with focused password field succeeds with scrubbed tree");
        std::fs::write(&mode_file, "png2x").unwrap();
        let focused_err = engine
            .call(make_ctx(8), AppMethod::Screenshot, json!({}))
            .await
            .expect_err("focused secure/password field in active tree must block screenshot");
        assert_eq!(focused_err.code(), "secure_input_active");
    }

    #[test]
    fn capture_reply_elements_with_nonzero_screen_origin_convert_to_window_local_and_fail_closed() {
        // Window at non-zero screen origin (500, 300), size 400x300 pt, 2x Retina (800x600 px).
        // Password field at screen (550, 350, 80, 20) -> window-local (50, 50, 80, 20)
        // -> 2x pixels [100..260) x [100..140), with 4px margin -> [96..264) x [96..144).
        let shot_basis = super::super::desktop::frames::Rect {
            x: 500.0,
            y: 300.0,
            w: 400.0,
            h: 300.0,
        };
        let mut reply_map = json!({
            "window_bounds": {"x": 500, "y": 300, "width": 400, "height": 300},
            "elements": [
                {"role": "AXSecureTextField", "value": "topsecret", "frame": {"x": 550, "y": 350, "w": 80, "h": 20}}
            ]
        })
        .as_object()
        .unwrap()
        .clone();
        let (rects, focused, basis_unknown) =
            extract_capture_reply_secure_state(&mut reply_map, Some(shot_basis));
        assert!(!focused);
        assert!(!basis_unknown);
        assert_eq!(reply_map["elements"][0]["value"], "[redacted]");
        assert_eq!(
            rects,
            vec![RedactRect {
                x: 50.0,
                y: 50.0,
                width: 80.0,
                height: 20.0,
            }]
        );

        let mut rgba = vec![0u8; 800 * 600 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[200, 220, 240, 255]);
        }
        let raw_png =
            super::super::private_mode::encode_png_rgba(800, 600, &rgba).expect("encode png");
        let redacted = redact_image_bytes(
            &raw_png,
            "image/png",
            &rects,
            RedactCoordSpace::WindowPoints {
                window_width: 400.0,
                window_height: 300.0,
            },
            Some((800, 600)),
            DEFAULT_REDACT_MARGIN_PX,
        )
        .expect("redaction must succeed");
        let (pw, ph, pixels) =
            super::super::private_mode::decode_png_rgba(&redacted).expect("decode png");
        assert_eq!((pw, ph), (800, 600));
        // Spot-check interior & corners of [96..264) x [96..144) are opaque black.
        for (x, y) in [(96u32, 96u32), (180, 120), (263, 143)] {
            let idx = ((y * pw + x) * 4) as usize;
            assert_eq!(
                &pixels[idx..idx + 4],
                &[0, 0, 0, 255],
                "pixel ({x},{y}) inside shifted Retina 2x secret box must be black"
            );
        }
        // Outside margin must remain untouched.
        for (x, y) in [(95u32, 120u32), (264, 120), (10, 10), (700, 500)] {
            let idx = ((y * pw + x) * 4) as usize;
            assert_eq!(&pixels[idx..idx + 4], &[200, 220, 240, 255]);
        }

        // Unknown window origin with secure element must fail closed (basis_unknown == true).
        let mut no_origin_map = json!({
            "elements": [
                {"role": "AXSecureTextField", "frame": {"x": 550, "y": 350, "w": 80, "h": 20}}
            ]
        })
        .as_object()
        .unwrap()
        .clone();
        let (no_origin_rects, _, no_origin_unknown) =
            extract_capture_reply_secure_state(&mut no_origin_map, None);
        assert!(no_origin_rects.is_empty());
        assert!(no_origin_unknown);

        // Resized window between element bounds and shot_basis must fail closed.
        let mut resized_map = json!({
            "window_bounds": {"x": 500, "y": 300, "width": 500, "height": 300},
            "elements": [
                {"role": "AXSecureTextField", "frame": {"x": 550, "y": 350, "w": 80, "h": 20}}
            ]
        })
        .as_object()
        .unwrap()
        .clone();
        let (resized_rects, _, resized_unknown) =
            extract_capture_reply_secure_state(&mut resized_map, Some(shot_basis));
        assert!(resized_rects.is_empty());
        assert!(resized_unknown);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observe_screenshot_with_inline_elements_at_nonzero_screen_origin_blacks_out_exact_pixels()
     {
        use base64::Engine as _;
        let dir = tempfile::Builder::new()
            .prefix("cua-redact-inline-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");

        // 2x Retina PNG (200x160 px) for a 100x80 pt window at non-zero screen origin (500, 300).
        let mut rgba = vec![0u8; 200 * 160 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[210, 230, 250, 255]);
        }
        let png_bytes =
            super::super::private_mode::encode_png_rgba(200, 160, &rgba).expect("encode test png");
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

        let extra = format!(
            r#"
        if name == "get_window_state":
            send({{"jsonrpc":"2.0","id":req_id,"result":{{
                "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/png","data":{png_b64:?}}}],
                "structuredContent":{{
                    "pid":42,"window_id":7,"window_title":"Vault Inline","snapshot_id":"snap-inline-1",
                    "window_bounds":{{"x":500,"y":300,"width":100,"height":80}},
                    "screenshot_width":200,"screenshot_height":160,"screenshot_scale":2.0,
                    "tree_markdown":"- [0] AXWindow \"Vault Inline\"\n  - [1] AXSecureTextField \"Secret\"",
                    "elements_complete":True,
                    "elements":[
                        {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Vault Inline","frame":{{"x":500,"y":300,"w":100,"h":80}}}},
                        {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXSecureTextField","label":"Secret","value":"pw","frame":{{"x":520,"y":320,"w":20,"h":10}}}}
                    ]
                }},
                "isError":False
            }}}})
            handled = True
"#
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "inline-redact-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        // Call Screenshot directly WITHOUT a prior GetWindowState so elements + image arrive in
        // the same observe reply on a non-zero screen origin (500, 300).
        let reply = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot with inline elements must redact accurately");
        let img = reply.image.expect("redacted AppImage");
        let (pw, ph, pixels) =
            super::super::private_mode::decode_png_rgba(&img.bytes).expect("decode redacted png");
        assert_eq!((pw, ph), (200, 160));
        // Screen (520,320,20,10) - origin (500,300) = window-local (20,20,20,10)
        // * 2x = [40..80) x [40..60), + 4px margin = [36..84) x [36..64).
        for y in 36..64 {
            for x in 36..84 {
                let idx = ((y * pw + x) * 4) as usize;
                assert_eq!(
                    &pixels[idx..idx + 4],
                    &[0, 0, 0, 255],
                    "inline-elements Retina 2x pixel ({x},{y}) must be opaque black"
                );
            }
        }
        assert_eq!(
            &pixels[(10 * 200 + 10) * 4..(10 * 200 + 10) * 4 + 4],
            &[210, 230, 250, 255]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn screen_recording_guide_gate_shows_once_per_session_in_engine_and_surfaces_bundle_error()
     {
        let dir = tempfile::tempdir().unwrap();
        let desk = Arc::new(Desk::default());
        let app = dir.path().join("Fake.app");
        let exe = app.join("Contents/MacOS/helper");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            r#"<plist><dict><key>CFBundleDisplayName</key><string>GOAT 2 Computer Use (Nightly)</string></dict></plist>"#,
        )
        .unwrap();
        // Fake helper: Accessibility is already granted, Screen Recording stays denied.
        let script = r#"#!/bin/sh
echo '{"type":"hello","protocol":1,"pid":4242,"bundleId":"si.goat.goat2.dev.computer-use","features":["watch","sessions","overlayAck"]}'
read line
echo '{"id":"grants","result":{"accessibility":true,"screenRecording":false}}'
read line
"#;
        std::fs::write(&exe, script).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let helper = super::super::driver::HelperApp {
            app: app.clone(),
            executable: exe,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let engine = helper_engine(desk, helper, dir.path());
        let guide = Arc::new(Guide::default());
        engine.set_guide(guide.clone());

        // 1st denied wait in session `thread-1`: shows the Screen Recording guide once.
        let mut c1 = ctx(None, None);
        c1.deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let err1 = engine
            .wait_for_grants(&c1)
            .await
            .expect_err("pending without screen recording");
        assert_eq!(err1.code(), "computer_use_permission_pending");
        assert_eq!(*guide.shown.lock().unwrap(), vec!["screen_recording"]);

        // 2nd denied wait in the SAME session (even on a new run): gate suppresses re-showing the
        // Screen Recording guide so repeated CUA calls never loop OS TCC prompts.
        let mut c2 = ctx(None, None);
        c2.run_id = RunId::new("run-2");
        c2.deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let err2 = engine
            .wait_for_grants(&c2)
            .await
            .expect_err("still pending without screen recording");
        assert_eq!(err2.code(), "computer_use_permission_pending");
        assert_eq!(
            *guide.shown.lock().unwrap(),
            vec!["screen_recording"],
            "second denied call in same session must not re-open the Screen Recording guide"
        );

        // Direct surface error helper also honors 1x-per-session gating with exact bundle metadata.
        let first_err = engine.screen_recording_not_ready_error(
            "fresh-session",
            "GOAT 2 Computer Use (Nightly)",
            Some(&app),
        );
        let first_details = first_err.details.expect("first surface error details");
        assert_eq!(first_details["showPermissionGuide"], json!(true));
        assert_eq!(
            first_details["displayName"],
            json!("GOAT 2 Computer Use (Nightly)")
        );
        assert_eq!(
            first_details["bundlePath"],
            json!(app.display().to_string())
        );

        let second_err = engine.screen_recording_not_ready_error(
            "fresh-session",
            "GOAT 2 Computer Use (Nightly)",
            Some(&app),
        );
        assert_eq!(
            second_err.details.expect("second details")["showPermissionGuide"],
            json!(false)
        );
    }

    #[test]
    fn refused_app_reply_preserves_structured_human_yield_metadata() {
        let envelope = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "refused",
                    "code": "foreground_window_input_active",
                    "human_yield": true,
                    "frontmost": "com.apple.Safari",
                    "window_scope": "same_window",
                    "idle_ms": 180,
                    "retry_after_ms": 1500
                }
            }
        });
        let error = driver_error(&envelope, Some("click"), None).expect("human_yield error");
        let reply = refused_app_reply(&envelope, &error);
        assert_eq!(reply.value["category"], "refused");
        assert_eq!(reply.value["refusal"]["code"], "human_yield");
        assert_eq!(
            reply.value["refusal"]["driverCode"],
            "foreground_window_input_active"
        );
        assert_eq!(reply.value["refusal"]["humanYield"], true);
        assert_eq!(reply.value["refusal"]["frontmost"], "com.apple.Safari");
        assert_eq!(reply.value["refusal"]["windowScope"], "same_window");
        assert_eq!(reply.value["refusal"]["idleMs"], 180);
        assert_eq!(reply.value["refusal"]["retryAfterMs"], 1500);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn df704_session_ended_revives_via_start_session_with_generation_scoped_label() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let state_file = dir.path().join("state.json");
        let extra = format!(
            r#"
        state_path = {state_file:?}
        def load_state():
            if os.path.exists(state_path):
                with open(state_path) as sf:
                    return json.load(sf)
            return {{"starts": 0, "list_apps": 0}}
        def save_state(st):
            with open(state_path, "w") as sf:
                json.dump(st, sf)
        if name == "start_session":
            st = load_state()
            st["starts"] += 1
            save_state(st)
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "")}})}})
            handled = True
        elif name == "list_apps":
            st = load_state()
            st["list_apps"] += 1
            save_state(st)
            if st["list_apps"] == 2 and st["starts"] < 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "session ended")}})
                handled = True
"#
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-df704-revive", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
        )
        .await
        .expect("first list_apps succeeds");
        let gen1 = engine.inner.lock().await.generation;

        // Second list_apps hits `session_ended` -> Step 1 must revive via `start_session` on the
        // existing transport (same generation) with `goat-host-1` and recover cleanly!
        let _ = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect("DF-704: session_ended must revive via start_session and succeed");
        let gen2 = engine.inner.lock().await.generation;
        assert_eq!(
            gen2, gen1,
            "DF-704 Step 1: successful revival must reuse existing driver generation"
        );

        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let start_sessions: Vec<&str> = logged
            .iter()
            .filter(|e| e["tool"].as_str() == Some("start_session"))
            .filter_map(|e| e["args"]["session"].as_str())
            .collect();
        assert_eq!(
            start_sessions,
            vec!["goat-host-1", "goat-host-1"],
            "DF-704 Step 1 + Step 4: startup and revival must use generation-scoped label goat-host-1"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn df704_session_ended_recycles_driver_when_revival_fails_and_no_other_thread_in_flight()
    {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let state_file = dir.path().join("state.json");
        let extra = format!(
            r#"
        state_path = {state_file:?}
        def load_state():
            if os.path.exists(state_path):
                with open(state_path) as sf:
                    return json.load(sf)
            return {{"starts": 0, "list_apps": 0}}
        def save_state(st):
            with open(state_path, "w") as sf:
                json.dump(st, sf)
        if name == "start_session":
            st = load_state()
            st["starts"] += 1
            save_state(st)
            # Initial startup (1st) and post-recycle startup (3rd) succeed; in-place revival (2nd) fails.
            if st["starts"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "cannot revive")}})
                handled = True
        elif name == "list_apps":
            st = load_state()
            st["list_apps"] += 1
            save_state(st)
            if st["list_apps"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "session ended")}})
                handled = True
"#
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-df704-recycle", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
        )
        .await
        .expect("first list_apps succeeds");
        let gen1 = engine.inner.lock().await.generation;

        // Second call hits session_ended and revival start_session fails -> Step 2 drops cached driver.
        let err = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect_err("revival failure returns refusal so caller retries");
        assert_eq!(
            err.recovery_action(),
            Some("retry"),
            "DF-704 Step 4: session_ended must advise retry, not stop"
        );
        assert!(
            engine.inner.lock().await.driver.is_none(),
            "DF-704 Step 2: failed revival with no other thread in flight must recycle cached driver"
        );

        // Next call spawns generation 2 with session label `goat-host-2` and succeeds!
        let _ = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .expect("call after recycle succeeds on fresh driver");
        let gen2 = engine.inner.lock().await.generation;
        assert_eq!(gen2, gen1 + 1, "driver generation must bump after recycle");

        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let start_sessions: Vec<&str> = logged
            .iter()
            .filter(|e| e["tool"].as_str() == Some("start_session"))
            .filter_map(|e| e["args"]["session"].as_str())
            .collect();
        assert_eq!(
            start_sessions,
            vec!["goat-host-1", "goat-host-1", "goat-host-2"],
            "DF-704 Step 4: recycled driver must receive fresh generation-scoped session goat-host-2"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn df704_drain_guard_defers_driver_recycle_while_another_thread_is_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let state_file = dir.path().join("state.json");
        let extra = format!(
            r#"
        state_path = {state_file:?}
        def load_state():
            if os.path.exists(state_path):
                with open(state_path) as sf:
                    return json.load(sf)
            return {{"starts": 0, "list_apps": 0}}
        def save_state(st):
            with open(state_path, "w") as sf:
                json.dump(st, sf)
        if name == "start_session":
            st = load_state()
            st["starts"] += 1
            save_state(st)
            if st["starts"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "cannot revive")}})
                handled = True
        elif name == "list_apps":
            st = load_state()
            st["list_apps"] += 1
            save_state(st)
            if st["list_apps"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "session ended")}})
                handled = True
"#
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-df704-drain", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
        )
        .await
        .expect("first list_apps succeeds");
        let gen1 = engine.inner.lock().await.generation;

        // Simulate another thread having an active in-flight call on this engine.
        let other_guard = InFlightGuard::enter(
            &engine.in_flight_calls,
            &engine.in_flight_threads,
            ThreadId("thread-other".into()),
            engine.activity_handle(),
        );

        let _err = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect_err("revival failed");
        assert!(
            engine.inner.lock().await.driver.is_some(),
            "DF-704 Step 2 drain guard: must NOT drop cached driver while another thread is in flight"
        );
        assert_eq!(engine.inner.lock().await.generation, gen1);

        // Once the other thread finishes, the next call recycles cleanly to generation 2.
        drop(other_guard);
        let _ = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .expect("call after drain completes recycles cleanly to generation 2");
        assert_eq!(engine.inner.lock().await.generation, gen1 + 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn df704_protocol_errors_session_required_and_transport_lease_required_never_revive_or_recycle()
     {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let state_file = dir.path().join("state.json");
        let extra = format!(
            r#"
        state_path = {state_file:?}
        def load_state():
            if os.path.exists(state_path):
                with open(state_path) as sf:
                    return json.load(sf)
            return {{"list_apps": 0}}
        def save_state(st):
            with open(state_path, "w") as sf:
                json.dump(st, sf)
        if name == "list_apps":
            st = load_state()
            st["list_apps"] += 1
            save_state(st)
            if st["list_apps"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_required"}}}}, "session required")}})
                handled = True
            elif st["list_apps"] == 3:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "transport_lease_required"}}}}, "lease required")}})
                handled = True
"#
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "fake-driver-df704-proto", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

        let _ = wait_fake_driver_startup(
            &log,
            engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
        )
        .await
        .expect("first list_apps succeeds");
        let gen1 = engine.inner.lock().await.generation;

        let _ = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect_err("session_required must return error without reviving");
        assert!(engine.inner.lock().await.driver.is_some());
        assert_eq!(engine.inner.lock().await.generation, gen1);

        let _ = engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect_err("transport_lease_required must return error without reviving");
        assert!(engine.inner.lock().await.driver.is_some());
        assert_eq!(engine.inner.lock().await.generation, gen1);

        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let start_count = logged
            .iter()
            .filter(|e| e["tool"].as_str() == Some("start_session"))
            .count();
        assert_eq!(
            start_count, 1,
            "DF-704 Step 3: session_required and transport_lease_required must NEVER trigger start_session revival or driver recycle"
        );
    }

    #[test]
    fn non_bundled_service_host_missing_driver_error_explains_outside_app_bundle() {
        let standalone = std::path::Path::new("/Users/example/.local/bin/goat2-host");
        let err = CuaAppEngine::missing_driver_error(Some(standalone), None, true);
        assert_eq!(err.code(), "computer_use_driver_missing");
        assert_eq!(err.effect(), Effect::NotSent);
        assert!(
            err.message().contains("outside a GOAT 2 app bundle"),
            "expected honest outside-app-bundle message, got: {}",
            err.message()
        );
        assert!(
            !err.message()
                .contains("This build has no computer use driver."),
            "non-bundled host must not emit misleading build-has-no-driver text"
        );

        let with_detail = CuaAppEngine::missing_driver_error(
            Some(standalone),
            Some(
                "goat2-host is running outside a GOAT 2 app bundle, so no bundled Computer Use helper is available here.",
            ),
            true,
        );
        assert_eq!(with_detail.code(), "computer_use_driver_missing");
        assert!(
            with_detail
                .message()
                .contains("outside a GOAT 2 app bundle")
        );

        // Synthetic test engine (no data_dir, no diagnostic) preserves default message.
        let synthetic = CuaAppEngine::missing_driver_error(None, None, false);
        assert_eq!(synthetic.code(), "computer_use_driver_missing");
        assert_eq!(
            synthetic.message(),
            "This build has no computer use driver."
        );
    }

    #[test]
    fn c1_per_input_rpc_deadline_caps_at_12s_and_extends_for_hold_ms() {
        let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        assert_eq!(engine.input_rpc_timeout(), Duration::from_secs(12));
        let now = tokio::time::Instant::now();
        let long_cell = now + Duration::from_secs(60);
        let capped = engine.capped_input_rpc_deadline(now, long_cell, &json!({"key": "a"}));
        assert_eq!(capped, now + Duration::from_secs(12));

        let short_cell = now + Duration::from_secs(3);
        assert_eq!(
            engine.capped_input_rpc_deadline(now, short_cell, &json!({"key": "a"})),
            short_cell
        );

        let held = engine.capped_input_rpc_deadline(
            now,
            long_cell,
            &json!({"key": "a", "duration_ms": 5000}),
        );
        assert_eq!(held, now + Duration::from_secs(17));

        let batch_held = engine.capped_input_rpc_deadline(
            now,
            long_cell,
            &json!({"steps": [{"tool": "press_key", "args": {"key": "a", "duration_ms": 2000}}, {"tool": "press_key", "args": {"key": "b", "duration_ms": 3000}}]}),
        );
        assert_eq!(batch_held, now + Duration::from_secs(17));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn c1_stuck_input_rpc_times_out_at_per_input_cap_before_long_cell_deadline() {
        let dir = tempfile::Builder::new()
            .prefix("cua-c1-cap-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let received = log.with_extension("stuck-received");
        let extra = format!(
            r#"
        if name == "press_key":
            with open({received:?}, "w") as marker:
                marker.write(str(os.getpid()))
            time.sleep(120)
            handled = True
"#,
            received = received.display().to_string(),
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "c1-cap-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        // Cap per-input RPC timeout to 1.5s while the cell deadline is 60s away.
        engine.set_input_rpc_timeout_for_test(Duration::from_millis(1500));
        let mut ctx = bound_ctx();
        ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        let started = std::time::Instant::now();
        let call = engine.call(ctx, AppMethod::PressKey, json!({"key": "a"}));
        tokio::pin!(call);
        let marker_wait = tokio::time::timeout(Duration::from_secs(10), async {
            while !received.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        tokio::select! {
            biased;
            res = &mut call => panic!("press_key ended before marker written: {res:?}"),
            seen = marker_wait => seen.expect("fake driver must receive press_key"),
        }
        let err = call
            .await
            .expect_err("stuck input must time out at per-input cap");
        let elapsed = started.elapsed();
        assert_eq!(err.code(), "unknown_outcome");
        assert_eq!(err.effect(), Effect::Unknown);
        assert!(
            elapsed < Duration::from_secs(15),
            "per-input cap must return well before 60s cell deadline, took {elapsed:?}"
        );
        assert!(engine.inner.lock().await.timeout_suspect);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn c2_macos_windowless_app_handle_supports_invoke_menu_without_window_id_and_refuses_windowed_calls()
     {
        let dir = tempfile::Builder::new()
            .prefix("cua-c2-wl-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": []})})
            handled = True
        elif name == "invoke_menu":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"status": "ok", "dispatched": True, "effect": "confirmed", "invoked": True})})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "c2-wl-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        let bound = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 0}),
            ),
        )
        .await
        .expect("windowless bind on macOS succeeds");
        assert_eq!(bound.value["windowId"], 0);
        assert_eq!(bound.value["hasWindow"], false);
        assert_eq!(bound.value["binding"]["windowId"], 0);

        let mut wl_ctx = bound_ctx();
        wl_ctx.binding = Some(crate::screen::app_port::AppBinding {
            pid: 42,
            window_id: 0,
        });
        let menu_reply = engine
            .call(
                wl_ctx.clone(),
                AppMethod::InvokeMenu,
                json!({"path": ["File", "New"]}),
            )
            .await
            .expect("invoke_menu works on macOS windowless handle");
        assert_eq!(menu_reply.effect, Effect::Started);

        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let menu_call = logged
            .iter()
            .find(|e| e["tool"].as_str() == Some("invoke_menu"))
            .expect("driver must receive invoke_menu");
        assert_eq!(menu_call["args"]["pid"], 42);
        assert!(
            menu_call["args"].get("window_id").is_none(),
            "windowless invoke_menu must omit window_id per goat-cu #356 contract: {menu_call}"
        );

        let obs_err = engine
            .call(wl_ctx, AppMethod::GetAccessibilityTree, json!({}))
            .await
            .expect_err("observe on windowless handle must refuse cleanly");
        assert_eq!(obs_err.code(), "target_missing");
        assert_eq!(obs_err.effect(), Effect::NotSent);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn c3_call_press_key_batch_dispatches_single_run_steps_rpc_with_ordered_receipts() {
        let dir = tempfile::Builder::new()
            .prefix("cua-c3-batch-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        // Strictly validate goat-cu 0.73.1-goat.6 BatchScope schema: app_scope allows ONLY
        // `apps` (non-empty list of strings) and optional `delivery` ("background"|"foreground"),
        // rejecting unknown keys like `pid`/`window_id` inside `app_scope` with `invalid_batch`.
        let extra = r#"
        if name == "run_steps":
            scope = args.get("app_scope")
            if not isinstance(scope, dict) or set(scope.keys()) - {"apps", "delivery"}:
                send({"jsonrpc": "2.0", "id": req_id, "result": err_result({"code": "invalid_batch", "executed": 0, "detail": "unknown field in app_scope"})})
                handled = True
            elif not isinstance(scope.get("apps"), list) or not scope["apps"]:
                send({"jsonrpc": "2.0", "id": req_id, "result": err_result({"code": "invalid_batch", "executed": 0, "detail": "missing app_scope.apps"})})
                handled = True
            else:
                steps = args.get("steps", [])
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                    "ok": True,
                    "total": len(steps),
                    "executed": len(steps),
                    "failed_step": None,
                    "steps": [{"index": i, "tool": "press_key", "ok": True, "ms": 2} for i in range(len(steps))],
                })})
                handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "c3-batch-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        let audit_before = desk.audit_records.lock().unwrap().len();
        let mut c1 = bound_ctx();
        c1.call_id = 10;
        let mut c2 = bound_ctx();
        c2.call_id = 11;
        let mut c3 = bound_ctx();
        c3.call_id = 12;
        let outcomes = engine
            .call_press_key_batch(&[
                (c1, json!({"key": "a"})),
                (c2, json!({"key": "b"})),
                (c3, json!({"key": "c"})),
            ])
            .await
            .expect("C3 batch fast-path must handle same-target press_key");
        assert_eq!(outcomes.len(), 3);
        for (idx, outcome) in outcomes.into_iter().enumerate() {
            let reply = outcome.expect("step ok");
            assert_eq!(reply.effect, Effect::Started);
            assert_eq!(reply.value["category"], "confirmed");
            assert_eq!(reply.value["result"]["stepIndex"], idx);
            assert_eq!(reply.value["result"]["stepDurationMs"], 2);
        }
        // 3 pre-attempt + 3 terminal audit records written for the 3 batched steps.
        assert_eq!(
            desk.audit_records.lock().unwrap().len() - audit_before,
            6,
            "must emit pre-attempt + terminal audit records for every batched step"
        );

        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let run_steps_calls: Vec<&Value> = logged
            .iter()
            .filter(|e| e["tool"].as_str() == Some("run_steps"))
            .collect();
        let single_press_calls: Vec<&Value> = logged
            .iter()
            .filter(|e| e["tool"].as_str() == Some("press_key"))
            .collect();
        assert_eq!(run_steps_calls.len(), 1, "expected 1 batched run_steps RPC");
        assert!(
            single_press_calls.is_empty(),
            "must not emit individual press_key RPCs"
        );
        assert_eq!(run_steps_calls[0]["args"]["pid"], 42);
        assert_eq!(run_steps_calls[0]["args"]["window_id"], 7);
        assert_eq!(
            run_steps_calls[0]["args"]["app_scope"],
            json!({"apps": ["com.apple.TextEdit"], "delivery": "background"})
        );
        assert_eq!(run_steps_calls[0]["args"]["verify"], "checkpoint");
        assert_eq!(
            run_steps_calls[0]["args"]["steps"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn c3_press_key_batch_respects_user_in_control_revocation_and_fail_closed_audit() {
        let dir = tempfile::Builder::new()
            .prefix("cua-c3-gates-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                "pid": 42, "window_id": 7, "window_title": "Doc",
                "window_bounds": {"x": 0, "y": 0, "width": 600, "height": 400},
                "tree_markdown": "- [0] AXWindow \"Doc\"",
                "elements_complete": True,
                "snapshot_id": "snap-1",
                "elements": [{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc"}]
            })})
            handled = True
        elif name == "run_steps":
            steps = args.get("steps", [])
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                "ok": True,
                "total": len(steps),
                "executed": len(steps),
                "failed_step": None,
                "steps": [{"index": i, "tool": "press_key", "ok": True, "ms": 1} for i in range(len(steps))],
            })})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "c3-gates-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk.clone()));
        let hub = engine.build_live_frames_hub();
        let tid = startup_ctx().thread;

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");
        let obs_ctx = bound_ctx();
        engine
            .call(obs_ctx.clone(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe populates window bounds");

        let mut c1 = bound_ctx();
        c1.call_id = 10;
        let mut c2 = bound_ctx();
        c2.call_id = 11;
        let batch = vec![
            (c1.clone(), json!({"key": "a"})),
            (c2.clone(), json!({"key": "b"})),
        ];

        // 1. user_in_control: call_press_key_batch must fall back (`None`) and send 0 run_steps.
        use goat2_host_screen::screen::live_control::{ControlAlive, ControlRevokedCallback};
        use std::sync::atomic::AtomicBool;
        let on_revoked: ControlRevokedCallback = Arc::new(|_| {});
        hub.take_control(
            88,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &tid,
            on_revoked,
        )
        .await
        .expect("take desktop live control");
        assert!(
            engine.call_press_key_batch(&batch).await.is_none(),
            "call_press_key_batch must not bypass user_in_control"
        );
        hub.release_all_for_connection(88);

        // 2. Revoked approval: after revoking com.apple.TextEdit and denying/clearing desk answer,
        // call_press_key_batch must drain revocations and fall back (`None`) without sending.
        *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
        desk.revoked
            .lock()
            .unwrap()
            .push((tid.clone(), "COM.APPLE.TEXTEDIT".into()));
        assert!(
            engine.call_press_key_batch(&batch).await.is_none(),
            "call_press_key_batch must not bypass revoked/denied approval"
        );

        // 3. Fail-closed pre-attempt desk.audit: re-allow & re-bind on a fresh run, then inject
        // failure on the next audit call.
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let mut rebind_ctx = startup_ctx();
        rebind_ctx.run_id = RunId::new("run-2");
        engine
            .call(
                rebind_ctx,
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            )
            .await
            .expect("rebind after revocation");
        let mut c1_run2 = c1.clone();
        c1_run2.run_id = RunId::new("run-2");
        let mut c2_run2 = c2.clone();
        c2_run2.run_id = RunId::new("run-2");
        let batch_run2 = vec![
            (c1_run2, json!({"key": "a"})),
            (c2_run2, json!({"key": "b"})),
        ];
        let next_audit = desk.audit_calls.load(std::sync::atomic::Ordering::SeqCst) + 1;
        desk.audit_fail_on
            .store(next_audit, std::sync::atomic::Ordering::SeqCst);
        let audit_outcomes = engine
            .call_press_key_batch(&batch_run2)
            .await
            .expect("fail-closed audit returns explicit errors");
        assert_eq!(audit_outcomes.len(), 2);
        for outcome in audit_outcomes {
            let err = outcome.expect_err("audit failure must fail closed");
            assert_eq!(err.code(), "computer_audit_unavailable");
            assert_eq!(err.effect(), Effect::NotSent);
        }

        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(
            !logged
                .iter()
                .any(|e| e["tool"].as_str() == Some("run_steps")),
            "zero run_steps RPCs may be dispatched under user_in_control, revocation, or audit failure"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn c3_press_key_batch_reports_unknown_outcome_for_siblings_when_no_failed_step() {
        let dir = tempfile::Builder::new()
            .prefix("cua-c3-unk-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "run_steps":
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32000, "message": "driver transport interrupted mid-batch"}})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "c3-unk-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk);

        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");

        let mut c1 = bound_ctx();
        c1.call_id = 10;
        let mut c2 = bound_ctx();
        c2.call_id = 11;
        let mut c3 = bound_ctx();
        c3.call_id = 12;
        let outcomes = engine
            .call_press_key_batch(&[
                (c1, json!({"key": "a"})),
                (c2, json!({"key": "b"})),
                (c3, json!({"key": "c"})),
            ])
            .await
            .expect("batch returns outcomes");
        assert_eq!(outcomes.len(), 3);
        let e0 = outcomes[0].as_ref().expect_err("step 0 errored");
        assert_eq!(e0.effect(), Effect::Unknown);
        for (idx, outcome) in outcomes.iter().enumerate().skip(1) {
            let err = outcome.as_ref().expect_err("sibling errored");
            assert_eq!(
                err.effect(),
                Effect::Unknown,
                "step {idx} must report Effect::Unknown (not NotSent) when failed_step is absent"
            );
            assert_eq!(err.code(), "unknown_outcome");
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn c2_macos_windowless_bind_by_name_approves_live_bundle_even_if_stale_row_precedes_it() {
        let dir = tempfile::Builder::new()
            .prefix("cua-c2-name-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 0, "running": False, "bundle_id": "com.stale.App", "name": "SharedName"},
                {"pid": 55, "running": True, "bundle_id": "com.real.DeniedApp", "name": "SharedName"}
            ]})})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": []})})
            handled = True
"#;
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
        let exe = write_fake_mcp_executable(dir.path(), "c2-name-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        struct PerAppDesk;
        #[async_trait]
        impl ApprovalDesk for PerAppDesk {
            async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
                Ok(())
            }
            async fn answer(&self, _: &ThreadId, _: &RunId, app: &str) -> Option<AppAnswer> {
                if app == "com.stale.App" {
                    Some(AppAnswer::AlwaysAllow)
                } else {
                    Some(AppAnswer::Deny)
                }
            }
        }
        let engine = CuaAppEngine::new(Some(launch), None, Arc::new(PerAppDesk));
        let err = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"name": "SharedName", "window_id": 0}),
            ),
        )
        .await
        .expect_err("windowless bind by name must check approval for the running row's bundle_id");
        assert_eq!(err.code(), "app_denied");
        assert_eq!(err.effect(), Effect::NotSent);
    }

    #[tokio::test]
    async fn df411_attach_settings_syncs_cua_strict_input_guards_live() {
        let engine = Arc::new(CuaAppEngine::new(None, None, Arc::new(Desk::default())));
        assert!(engine.strict_input_guards());
        let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
        engine.attach_settings(rx);
        assert!(engine.strict_input_guards());
        tx.send_modify(|s| s.cua_strict_input_guards = false);
        assert!(!engine.strict_input_guards());
        tx.send_modify(|s| s.cua_strict_input_guards = true);
        assert!(engine.strict_input_guards());
    }
}
