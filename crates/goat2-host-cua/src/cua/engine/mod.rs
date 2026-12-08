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

mod approve_list;
mod bind;
mod call;
mod callbacks;
mod construct;
mod cursor_targets;
mod gate;
mod input;
mod input_reply;
mod launch;
mod live_providers;
mod live_targets;
mod menu_select_wait;
mod observe;
mod readiness_wedge;
mod session;
mod settings_overlay;
mod stop;

use self::input_reply::{
    DriverEvidenceVia, InputDispatch, can_pass_through_refusal, cua_action_points,
    driver_cursor_config, input_reply, input_reply_from_result, refused_app_reply,
    retire_driver_reads,
};
use self::readiness_wedge::{
    DriverWedgeKind, driver_envelope_wedge_kind, evaluate_non_macos_readiness,
    is_pre_dispatch_step_refusal_code, is_run_steps_rewritten_press_key,
    is_valid_batch_scope_identity, is_valid_driver_executable, linux_session_not_ready,
    obj_has_possible_commit_signal,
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
    /// Whether whole-desktop foreground control was explicitly declined for `thread`'s `run`.
    async fn foreground_denied(&self, _thread: &ThreadId, _run: &RunId) -> bool {
        false
    }
    /// Whether a person explicitly mentioned `app` (`@App` / `@Window`) in a person-authored
    /// message on `thread` and has not subsequently revoked it. Honored only on `FullAccess`
    /// threads so bound scheduled / follow-up runs on the same thread keep mention admission.
    async fn thread_mentioned_app(&self, _thread: &ThreadId, _app: &str) -> bool {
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
    /// True after any driver call timed out or returned a wedged-driver signal: never replay
    /// mutations, and recycle the driver connection on the next call (bumping `generation` and
    /// retiring stale reads/snapshots).
    timeout_suspect: bool,
    /// Consecutive `desktop_busy` refusals on the current driver generation without an intervening
    /// successful mutating call (reads bypass `desktop-input.lock` and never reset this counter).
    /// Reaching `DESKTOP_BUSY_RECYCLE_THRESHOLD` arms `timeout_suspect`.
    consecutive_desktop_busy: u32,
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
    /// Bindings created implicitly by app name/bundle (no explicit `windowId` or window mention),
    /// eligible for read-only ghost-window single-replacement rebinding (`CUA-N1`).
    implicit_window_bindings: HashSet<(ThreadId, u64, u64)>,
    /// Bound windows by (thread, targetRef id).
    bound: HashMap<(ThreadId, String), BoundWindow>,
    /// Runs that explicitly called `end_foreground` to relinquish an explicit (non-full-access)
    /// foreground approval.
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
    if !error.candidate_windows.is_empty() {
        out = out.with_candidate_windows(error.candidate_windows.clone());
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
        match driver_envelope_wedge_kind(envelope) {
            DriverWedgeKind::Immediate => {
                self.timed_out
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            DriverWedgeKind::LockContended => {}
            DriverWedgeKind::None => {
                if envelope.get("status").and_then(Value::as_str) == Some("settled") {
                    self.settled
                        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                }
            }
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
    timed_out: std::sync::atomic::AtomicBool,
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
        if driver_envelope_wedge_kind(&reply.envelope) == DriverWedgeKind::Immediate {
            self.timed_out
                .store(true, std::sync::atomic::Ordering::Release);
        }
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
                if driver_envelope_wedge_kind(&reply.envelope) == DriverWedgeKind::Immediate {
                    self.timed_out
                        .store(true, std::sync::atomic::Ordering::Release);
                }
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

// impl CuaAppEngine: one topic per child module (construct.rs ... live_targets.rs).

struct EngineLiveControlProvider(Arc<CuaAppEngine>);

struct EngineDesktopLiveControlProvider(Arc<CuaAppEngine>);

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
            let ready = evaluate_non_macos_readiness(
                exe.as_deref(),
                &preflight,
                self.driver_missing_cause(),
            );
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
        // A build without a computer-use driver says so first: no session can fix that, so a
        // headless session must not be blamed for it. Resolving the launch may provision the
        // driver (an opt-in download, a --version check) but starts no session probe; that waits
        // for the gate below.
        let (probe, diagnostic) = self.resolve_probe().await;
        if probe.is_none() && self.launch.is_none() {
            // #4147: say why for this platform and install kind, with a next step that works.
            let cause = self.driver_missing_cause();
            if let Some(reason) = diagnostic
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                tracing::warn!(
                    target: "goat2_host::cua::engine",
                    cause = cause.as_str(),
                    diagnostic_reason = reason,
                    "computer use driver resolution failed"
                );
            }
            return AppReadiness::NotReady {
                code: crate::cua::driver_setup::DRIVER_MISSING_CODE,
                next_step: cause.next_step(),
            };
        }
        // Linux: a session that cannot run computer use (no display as in SSH or a headless
        // service, no session bus, no usable XDG_RUNTIME_DIR) is refused here, before a probe
        // driver starts and waits on a display or a portal prompt nobody can answer.
        #[cfg(target_os = "linux")]
        {
            // A gate that could not run refuses too: fail closed.
            let gate = tokio::task::spawn_blocking(super::permissions::probe_linux_session_gate)
                .await
                .unwrap_or(Some("computer_use_unavailable"));
            if let Some(ready) = linux_session_not_ready(gate) {
                *self.ready.lock().expect("ready cache") =
                    Some((std::time::Instant::now(), ready.clone()));
                return ready;
            }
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
        let preflight_block = probed.preflight_block;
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
            // A macOS host outside the GOAT 2 app (a server install, a launchd service) can never
            // prove its grants: say so instead of sending the person to a terminal-free relaunch.
            R::IdentityUnverified
                if self.driver_missing_cause()
                    == crate::cua::driver_setup::DriverMissingCause::MacOutsideApp =>
            {
                AppReadiness::NotReady {
                    code: "computer_use_identity_unverified",
                    next_step: crate::cua::driver_setup::DriverMissingCause::MacOutsideApp
                        .next_step(),
                }
            }
            R::IdentityUnverified => AppReadiness::NotReady {
                code: "computer_use_identity_unverified",
                next_step: "Use computer use from the GOAT 2 app itself (not from a terminal), then make a new request.",
            },
            // A blocking platform preflight (Linux GNOME 50+ Wayland, Wayland backend off, ...)
            // answers with its own code and next step.
            R::DriverUnavailable if preflight_block.is_some() => {
                linux_session_not_ready(preflight_block).unwrap_or(AppReadiness::NotReady {
                    code: "computer_use_unavailable",
                    next_step: "Quit and reopen GOAT 2, then make a new request.",
                })
            }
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
                        && map.get("settle") != Some(&Value::Bool(true))
                        && !map
                            .get("waitForSettle")
                            .is_some_and(|v| *v != Value::Bool(false) && !v.is_null())
                        && !requests_foreground_delivery(map)
                        && !map.contains_key("elementRef")
                        && !map.contains_key("selector")
                        && !map.contains_key("x")
                        && !map.contains_key("y")
                        && !map.contains_key("point")
                        && !map.contains_key("holdMs")
                        && !map.contains_key("hold_ms")
                        && !map.contains_key("duration_ms")
                        && !map
                            .get("key")
                            .and_then(Value::as_str)
                            .is_some_and(is_run_steps_rewritten_press_key)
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

        // B5/B3: Validate and materialize the exact `steps` payload on a scratch `BoundWindow`
        // BEFORE writing pre-attempt audit records, draining `preflighted_browser_groups`, or
        // mutating live `bound`/`cell_trackers`. Once pre-attempt audit records are written we
        // never return `None` to fall back sequentially.
        //
        // B3 (`cua-driver-rs-v0.73.1-goat.6` schema): strip typed `"target"` / `"scope"` from each
        // step and pass flat `"pid"` / `"window_id"` instead. `batch_tools.rs::needs_lookup` checks
        // only `args.get("pid").is_some()` and injects top-level `pid`/`window_id` whenever flat
        // `pid` is absent, which otherwise collides with `"target"` in
        // `action_target.rs::normalize_action_target` (`invalid_action_target` 100% of the time).
        let steps: Vec<Value> = {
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
            let mut built = Vec::with_capacity(calls.len());
            for (_ctx, raw_args) in calls {
                let mut args_map = raw_args.as_object()?.clone();
                args_map.remove("batch");
                args_map.remove("targetRef");
                let (normalized, forwarding_opts) =
                    normalize_input_forwarding("press_key", &args_map).ok()?;
                let prepared = prepare_desktop_input(
                    "press_key",
                    &normalized,
                    &mut scratch,
                    &resolve,
                    None,
                    driver_versions_for_input(&driver_ver),
                )
                .ok()?;
                let mut forwarded_step = prepared.forwarded;
                apply_input_forwarding("press_key", &forwarding_opts, &mut forwarded_step);
                forwarded_step.remove("target");
                forwarded_step.remove("scope");
                forwarded_step.insert("pid".into(), json!(target_pid));
                forwarded_step.insert("window_id".into(), json!(target_window_id));
                built.push(json!({
                    "tool": "press_key",
                    "args": Value::Object(forwarded_step),
                }));
            }
            built
        };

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
        if inner.cell_trackers.len() >= 256 && !inner.cell_trackers.contains_key(&tracker_key) {
            inner.cell_trackers.clear();
        }
        {
            let Inner {
                bound: bound_map,
                observations,
                cell_trackers,
                ..
            } = inner;
            if let Some(bound) = bound_map.get_mut(&first_key) {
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
                    if let Some(raw_map) = raw_args.as_object() {
                        let mut args_map = raw_map.clone();
                        args_map.remove("batch");
                        args_map.remove("targetRef");
                        if let Ok((normalized, _)) =
                            normalize_input_forwarding("press_key", &args_map)
                        {
                            let _ = prepare_desktop_input(
                                "press_key",
                                &normalized,
                                bound,
                                &resolve,
                                Some(tracker),
                                driver_versions_for_input(&driver_ver),
                            );
                        }
                    }
                }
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
                                let mut enriched = rep.clone();
                                if let (Some(step_obj), Some(parent_obj)) = (
                                    enriched.as_object_mut(),
                                    structured.and_then(Value::as_object),
                                ) {
                                    // B6 (fail-closed): `batch_tools.rs` step error reports often
                                    // omit `effect`/`status`. NEVER inherit `"refused"` when
                                    // either the step or parent carries a possible-commit signal,
                                    // when the step already has a non-refused effect, or when the
                                    // step code is not a known pre-dispatch refusal (so an
                                    // indeterminate/timed-out step can never downgrade to
                                    // `Ok(PassThroughRefusal)` / `Effect::NotSent`).
                                    let step_possible = obj_has_possible_commit_signal(step_obj);
                                    let parent_possible =
                                        obj_has_possible_commit_signal(parent_obj);
                                    let any_possible = step_possible || parent_possible;
                                    if any_possible && !step_obj.contains_key("safety") {
                                        if let Some(parent_safety) = parent_obj.get("safety")
                                            && parent_safety
                                                .get("possibleCommit")
                                                .and_then(Value::as_bool)
                                                == Some(true)
                                        {
                                            step_obj.insert("safety".into(), parent_safety.clone());
                                        } else {
                                            step_obj.insert(
                                                "safety".into(),
                                                json!({"possibleCommit": true}),
                                            );
                                        }
                                    }
                                    let step_has_non_refused_effect = step_obj
                                        .get("effect")
                                        .and_then(Value::as_str)
                                        .is_some_and(|e| e != "refused");
                                    let step_code_is_pre_dispatch = step_obj
                                        .get("code")
                                        .and_then(Value::as_str)
                                        .is_some_and(is_pre_dispatch_step_refusal_code);
                                    if !step_obj.contains_key("effect")
                                        && let Some(parent_effect) =
                                            parent_obj.get("effect").and_then(Value::as_str)
                                    {
                                        if parent_effect != "refused" {
                                            step_obj.insert("effect".into(), json!(parent_effect));
                                        } else if !any_possible && step_code_is_pre_dispatch {
                                            step_obj.insert("effect".into(), json!("refused"));
                                        }
                                    }
                                    if !step_obj.contains_key("status")
                                        && let Some(parent_status) =
                                            parent_obj.get("status").and_then(Value::as_str)
                                    {
                                        if parent_status != "refused" {
                                            step_obj.insert("status".into(), json!(parent_status));
                                        } else if !any_possible
                                            && !step_has_non_refused_effect
                                            && step_code_is_pre_dispatch
                                        {
                                            step_obj.insert("status".into(), json!("refused"));
                                        }
                                    }
                                }
                                json!({
                                    "status": "settled",
                                    "result": {
                                        "isError": true,
                                        "structuredContent": enriched,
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
            let step_duration_ms = match &*result {
                Ok(reply) => reply
                    .value
                    .pointer("/result/stepDurationMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(duration_ms),
                Err(error) if error.code() == "not_run" => 0,
                Err(_) => duration_ms,
            };
            let mut terminal = super::audit_log::Record::new(
                ctx,
                AppMethod::PressKey,
                Some(effect),
                result.is_ok(),
                Some(step_duration_ms),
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
mod tests;
