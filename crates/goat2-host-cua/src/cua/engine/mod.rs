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
//! - app.verifyState reads the window like app.observe, and with a condition waits like app.waitFor; select_text goes through the input gates
//!   to the driver's select_text.
//! - hover: a window-scoped move_cursor, which never moves the person's pointer
//!   (docs/parity/cursor.md R15). It answers a hover receipt only where the driver delivered a
//!   pointer-free hover (macOS AXShowAlternateUI / Electron / Chromium, Linux Hyprland), else a
//!   Tier 2 `hover_not_delivered` refusal; Windows refuses before dispatch (engine/hover.rs).
//!   list_menu_bar_extras is read-only.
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
    CursorHideConfirmation, HostCursorConfig, HostCursorEmitter, confirm_cursor_hidden_for,
    emit_host_cursor_frame, forget_all_host_cursors, forget_host_cursor,
    host_cursor_session_for_generation, is_session_dead_envelope, restore_driver_cursor_for,
    start_driver_cursor_session_for, sync_driver_cursor_for, with_cursor_session_for,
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
    requests_foreground_delivery, supports_foreground_delivery_mode, validate_menu_input,
    without_window_watch,
};
use super::desktop::observations::ScreenObservations;
use super::desktop::observe::{ObserveCall, ObserveDeps, ObserveDriver, forget_reads, run_observe};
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
use super::manifest::{AdmittedApp, admitted_app_from_id, app_key};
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
use super::window_liveness;
use crate::screen::app_basis::answered_from_notifications;
use crate::screen::app_port::{
    AppAvailabilityDiagnostic, AppAvailabilityReason, AppCallCtx, AppEngine, AppError, AppImage,
    AppMethod, AppReadiness, AppReply, CuaActivityState, Effect, TurnEndReason,
};

mod action_batch;
mod activity_stop;
mod app_engine;
mod approve_list;
mod batch_preflight;
mod bind;
mod cached_zoom;
mod call;
mod callbacks;
mod closed_menu;
mod construct;
mod cursor_targets;
mod driver_adapters;
mod dropdown_select;
mod errors_redaction;
mod expected_change;
mod final_frame;
mod find_text;
mod foreground_mark;
mod foreign_input;
mod gate;
mod guards;
mod hover;
mod idle_reclaim;
mod input;
mod input_reply;
mod launch;
#[cfg(target_os = "linux")]
mod linux_identity;
#[cfg(target_os = "linux")]
mod linux_session;
mod live_providers;
mod live_targets;
mod menu_select_wait;
mod observe;
mod readiness_wedge;
mod reliability;
mod reliability_rpc;
mod remote_proxy_guard;
mod secret_fill;
mod self_ui;
mod session;
mod settings_overlay;
mod settle;
mod shot_ingest;
mod silent_freeze;
mod stage_placement;
mod stale_relocation;
mod stop;
mod v0792_capabilities;
mod wave90b;
mod window_yield;

#[cfg(test)]
type WindowTextFake =
    Arc<dyn Fn(Value) -> Result<Value, crate::cua::helper::ServiceCallError> + Send + Sync>;

use self::activity_stop::{
    ActivityHandle, EngineStopHandle, MonitoredHumanEvent, hide_active_overlay_with_reason,
    pause_all_cursors_with, record_monitored_human_input,
};
use self::driver_adapters::{LaunchVia, ObserveVia, UnlockedWaitVia};
pub use self::errors_redaction::{app_error, secure_input_active};
pub use self::foreground_mark::ForegroundWindow;
pub use self::remote_proxy_guard::{
    REMOTE_SCREENSHOT_MAX_EDGE, is_remote_blocked_app, is_remote_blocked_tool,
};
use self::settle::SettleRequest;
pub use self::stage_placement::{StageAnswer, StageFrame, StageRequest};

/// `computer_use_disabled`: computer use is off on this host (#4146). Only a person turns it on,
/// so the next step never tells its reader (often an agent) to do it.
pub const COMPUTER_USE_DISABLED_MESSAGE: &str =
    "Computer use is turned off in Settings > Computer use.";
/// The next step for [COMPUTER_USE_DISABLED_MESSAGE].
pub const COMPUTER_USE_DISABLED_NEXT_STEP: &str = "Only a person can turn it back on, in Settings > Computer use. Ask them if you need desktop apps, and stop desktop app work until they do.";
/// [COMPUTER_USE_DISABLED_MESSAGE] and [COMPUTER_USE_DISABLED_NEXT_STEP] in one line, for answers
/// with a single text.
pub const COMPUTER_USE_DISABLED_TEXT: &str = "Computer use is turned off in Settings > Computer use. Only a person can turn it back on, in Settings > Computer use. Ask them if you need desktop apps, and stop desktop app work until they do.";
use self::errors_redaction::{
    collect_bound_window_secure_state, extract_capture_reply_secure_state, not_sent,
    permission_declined, push_unique_redact_rect, redaction_failed_refusal,
    screenshot_redact_coord_space, secure_refusal,
};
use self::guards::{
    CallSpan, CaptureOverlayGuard, InFlightGuard, OverlayActingGuard, OverlayToolGuard,
    SecureWatch, ShownGuide,
};
#[cfg(test)]
pub(crate) use self::input_reply::can_pass_through_refusal as test_can_pass_through_refusal;
use self::input_reply::{
    DriverEvidenceVia, InputDispatch, can_pass_through_refusal, cua_action_points,
    driver_cursor_config, input_reply, input_reply_from_result, refused_app_reply,
    retire_driver_reads,
};
use self::readiness_wedge::{
    DriverWedgeKind, driver_envelope_wedge_kind, evaluate_non_macos_readiness,
    is_pre_dispatch_step_refusal_code, is_run_steps_rewritten_press_key,
    is_valid_batch_scope_identity, is_valid_driver_executable, obj_has_possible_commit_signal,
    platform_preflight_not_ready,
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
    /// Whether `thread`'s `run` qualifies for `FullAccess` CUA auto-admission: either a
    /// person-started run on a `FullAccess` person-facing thread, or a run on a dispatched
    /// `FullAccess` child/launched thread whose entire ancestry chain stays `FullAccess`
    /// (non-Plan, non-external, non-scheduled) and whose inputs (and ancestor spawning/sending
    /// runs) trace back to authorized provenance. Default requires both [Self::full_access] and
    /// [Self::person_started].
    async fn full_access_run(&self, thread: &ThreadId, run: &RunId) -> bool {
        self.full_access(thread).await && self.person_started(thread, run).await
    }
    /// Whether `thread`'s `run` may use `app` without the per-app card (owner 2026-12-26: always in full
    /// access, whoever started the run). Only the per-app card asks this.
    async fn full_access_app_run(&self, thread: &ThreadId, run: &RunId, _app: &str) -> bool {
        self.full_access_run(thread, run).await
    }
    /// Whether `thread`'s `run` may control the foreground without the card (owner 2026-12-26: always
    /// in full access, whoever started the run). Typing a saved secret in the foreground does not ask
    /// this: it stays with [Self::full_access_run].
    async fn full_access_foreground_run(&self, thread: &ThreadId, run: &RunId) -> bool {
        self.full_access_run(thread, run).await
    }
    /// Open the foreground card for `thread`'s `run`, once. For a run that needs the person's answer
    /// although `computer_use.request` grants it the foreground (a saved secret).
    async fn ask_foreground(&self, _: &ThreadId, _: &RunId, _purpose: &str) -> Result<(), ()> {
        Err(())
    }
    /// Live [Self::full_access_app_run] for `thread`'s currently active run and the app a live preview
    /// or live control shows. `None` as in [Self::active_run_full_access].
    async fn active_run_full_access_app(&self, thread: &ThreadId, _app: &str) -> Option<bool> {
        self.active_run_full_access(thread).await
    }
    /// Live [Self::full_access_run] for `thread`'s currently active run (used by live preview frames and
    /// live view control so an unauthorized mid-run steer or run switch revokes access immediately
    /// without waiting for another app call). `None` falls back to the engine's cached flag (mock
    /// test desks only).
    async fn active_run_full_access(&self, _thread: &ThreadId) -> Option<bool> {
        None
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

/// How long a readiness answer is reused (the probe starts a driver).
const READY_FOR: Duration = Duration::from_secs(10);
/// Consecutive crashes or startup failures with zero answered calls before opening the crash-loop
/// circuit breaker.
const CRASH_LOOP_THRESHOLD: u32 = 3;
/// Default cooldown duration while the crash-loop circuit breaker is open.
const CRASH_LOOP_COOLDOWN: Duration = Duration::from_secs(15);
/// Maximum driver respawns permitted within [RESPAWN_CAP_WINDOW] before tripping the breaker.
/// Only respawns that recover from a driver fault are charged (see [DriverRestartReason]).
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

/// Why `driver_for_thread` starts a driver. Only starts that may come from a driver fault count
/// against the bounded respawn cap ([RESPAWN_CAP_MAX] per [RESPAWN_CAP_WINDOW]); the host's own
/// restart of a healthy driver does not, so approving many apps in a minute never reads as a
/// crash loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DriverRestartReason {
    /// No driver is running: the first start, or a start after a crash, a dropped connection, a
    /// dead session that could not be revived or a failed start. Charged.
    Start,
    /// The running driver is not trusted to answer: its connection is lost, a call timed out or
    /// wedged it (`timeout_suspect`), its session could not be revived
    /// (`session_recycle_pending`) or a cancelled capture left it unsettled
    /// (`capture_cancel_dirty`). Charged; the faulty driver is shut down even when the cap
    /// refuses its replacement.
    Recover,
    /// The host restarts a healthy driver on purpose: its capability manifest must admit a newly
    /// approved app, or new grants / the Esc tap need a fresh process
    /// (`Inner::reconfigure_restart_pending`). Never charged, so the cap never refuses it and
    /// never kills the healthy driver; the crash-loop cooldown still refuses it before the
    /// running driver is touched.
    Reconfigure,
}

impl DriverRestartReason {
    fn charges_respawn_cap(self) -> bool {
        !matches!(self, Self::Reconfigure)
    }
}

/// Live observer invoked whenever host-wide emergency stop state transitions.
pub type ControlStateObserver = Arc<dyn Fn(goat2_contracts::ComputerUseControlState) + Send + Sync>;

struct Inner {
    driver: Option<CuaDriver>,
    /// Per-driver-spawn 64-hex CSPRNG host authority token passed to `cua-driver` via
    /// `CUA_DRIVER_SECRET_FILL_HOST_KEY` and attached as `host_authority` on host-only
    /// `type_secret` RPCs. Cleared on driver drop; never logged.
    secret_fill_host_key: Option<goat2_host_screen::secrets::ZeroizingString>,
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
    /// The host shut a healthy driver down on purpose (new grants, Esc tap) so the next start
    /// reconfigures it; that start is not charged to the respawn cap. Consumed by the next start.
    reconfigure_restart_pending: bool,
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
    /// Processes whose windows a run raised, or tried to, with nobody's approval but full access. The
    /// window may stay in front after the lease, so a saved secret typed there needs the person
    /// whatever delivery the fill names, in every run.
    raised_unattended: HashSet<u64>,
    /// Active per-window foreground leases acquired via a successful `bring_to_front`, cleared on
    /// `end_foreground`, turn end, stop/pause/revoke, or target drop (`D017`).
    foreground_window_leases: HashSet<(ThreadId, RunId, u64)>,
    foreign: foreign_input::ForeignInputs,
    /// The engine's slot, here so dropping a target ends its hold.
    foreground_mark: foreground_mark::ForegroundSlot,
    /// Set while the silent-freeze recovery raises a window: that raise is no foreground hold.
    quiet_raise: bool,
    /// The newest admitted input of each thread, for the picture at its run's end.
    last_input: HashMap<ThreadId, AppCallCtx>,
    /// The place of the running call in an app.batch that goes one by one, if it is in one: such a
    /// step is never escalated to the foreground, and only the first may be sent again after a
    /// stale refusal.
    batch_step: Option<u64>,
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
    /// What the next driver dispatch checks on the clipboard counter; `send_input_raw` takes it.
    clipboard_intent: Option<crate::cua::desktop::clipboard_owner::ClipboardIntent>,
    /// The counter read right before a copy was sent (`Some(None)` when it could not be read).
    clipboard_copy_before: Option<Option<i64>>,
    observations: HashMap<ThreadId, ScreenObservations>,
    epoch: u64,
    snapshot_deltas: crate::cua::desktop::snapshot_delta::SnapshotDeltaStore,
    ephemeral_frames: crate::cua::desktop::ephemeral_screenshot::EphemeralScreenshotStore,
    active_recordings: crate::cua::native_recording::ActiveNativeRecordingTracker,
    silent_freeze: crate::cua::desktop::silent_freeze::SilentFreezeTracker,
    /// Whether the timer that forgets old screenshot fingerprints runs.
    shot_sweep: bool,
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
            self.snapshot_deltas
                .purge_window(thread.as_str(), bound.pid, bound.window_id);
            self.ephemeral_frames.purge_window(thread, bound.window_id);
            self.foreground_window_leases
                .retain(|(t, _, wid)| !(t == thread && *wid == bound.window_id));
            self.foreground_mark.clear_window(thread, bound.window_id);
            self.stale_targets
                .entry(thread.clone())
                .or_default()
                .record_dropped(target_id, bound.bundle_id.clone(), bound.window_id, reason);
        }
        if let Some(obs) = self.observations.get_mut(thread) {
            obs.evict_target(target_id);
        }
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
        self.observations.remove(thread);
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

pub struct CuaAppEngine {
    /// Host data dir for dynamic helper resolution & re-verification on every use;
    /// None in static unit tests constructed via [CuaAppEngine::new].
    data_dir: Option<std::path::PathBuf>,
    /// The launch and probe resolved when the engine was made: a fallback beside the per-use
    /// resolution of a real host, filled in by a background warm-up there (P4-B).
    boot: Arc<std::sync::OnceLock<construct::BootLaunch>>,
    desk: Arc<dyn ApprovalDesk>,
    inner: Arc<tokio::sync::Mutex<Inner>>,
    ready: Arc<std::sync::Mutex<Option<(std::time::Instant, AppReadiness)>>>,
    #[cfg(target_os = "linux")]
    linux_session: std::sync::Mutex<linux_session::LinuxSession>,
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
    /// Counts helper/driver reports that turned secure input on, so a watch that spans a call
    /// sees secure input that came and went between its samples.
    secure_input_rises: Arc<std::sync::atomic::AtomicU64>,
    #[cfg(test)]
    secure_input_override: Arc<std::sync::atomic::AtomicBool>,
    /// Test-only: stands in for a helper that reads window text.
    #[cfg(test)]
    window_text_override: std::sync::RwLock<Option<WindowTextFake>>,
    #[cfg(test)]
    secure_input_pid_override: Arc<std::sync::atomic::AtomicU32>,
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
    /// Window yields for a person using the desktop. Not a host-wide pause.
    window_yield: Arc<window_yield::WindowYield>,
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
    /// The window held in front, for the desktop shell.
    foreground_mark: foreground_mark::ForegroundSlot,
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
    /// Through a helper, where `escape_tap_available` comes from: the running helper's overlay
    /// channel only, never a permission probe (NEW-P1-ESC).
    helper_escape_tap: Arc<callbacks::HelperEscapeTap>,
    /// The system clipboard's change counter (same-cell paste ownership).
    pasteboard: Arc<dyn crate::cua::desktop::clipboard_owner::PasteboardChangeCount>,
    /// Seconds since the last hardware key press, click or scroll, or None where it is not known.
    person_idle: fn() -> Option<f64>,
    /// Presses closed menu items through the macOS helper.
    closed_menu: Arc<dyn closed_menu::ClosedMenuRpc>,
    /// Moves the held window through the macOS helper, and what it moved.
    stage_rpc: Arc<dyn stage_placement::StageRpc>,
    stage: stage_placement::StageState,
    /// Ids of finished runs for the worker that takes their last picture.
    ended_runs: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<String>>,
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
        Arc<std::sync::RwLock<Option<tokio::sync::watch::Receiver<goat2_contracts::HostSettings>>>>,
    /// Fallback enabled flag for unit tests without a settings watch (default true).
    enabled_default: Arc<std::sync::atomic::AtomicBool>,
    /// Explicit approval gate for remote shared-computer callers (`G2-DSK-5` 3b).
    remote_proxy_guard: Arc<remote_proxy_guard::RemoteApprovalGate>,
    /// Bumped on every screen lock and every turn-off through `set_enabled`: a capture compares
    /// it across its driver call, so a lock or turn-off reversed before the frame came back still
    /// drops that frame (`capture_stop_refusal`).
    hard_stop_epoch: std::sync::atomic::AtomicU64,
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
    /// The live frames hub this engine built for the host (`build_live_frames_hub`), stopped with it.
    live_frames_hub: Arc<std::sync::Mutex<std::sync::Weak<crate::cua::live_frames::LiveFramesHub>>>,
    idle_reclaim: Arc<idle_reclaim::ReclaimActivity>,
    idle_reclaim_task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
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
    /// Leases on GOAT's own window, off by default. They refine a refusal and never lift one.
    self_ui_leases: Arc<super::self_ui_lease::SelfUiLeaseBoundary>,
    /// Bitmask of `--compact` / `--read-only` MCP mode flags (`McpSessionFlags`).
    mcp_flags: std::sync::atomic::AtomicU8,
    /// Injectable macOS Stage Manager / `<1280pt` display layout probe.
    display_probe:
        std::sync::RwLock<Arc<dyn crate::cua::desktop::display_guard::DisplayLayoutProbe>>,
    /// Injectable live window-stack safety probe (delegates live OS probing to the driver in
    /// production while allowing deterministic policy fixtures in tests).
    window_stack_probe:
        std::sync::RwLock<Arc<dyn crate::cua::desktop::window_stack::LiveWindowStackProbe>>,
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

impl Drop for CuaAppEngine {
    fn drop(&mut self) {
        if let Some(task) = self
            .idle_reclaim_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            task.abort();
        }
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

#[allow(dead_code)]
fn _assert_send() {
    fn is_send<T: Send + Sync>() {}
    is_send::<CuaAppEngine>();
    let _ = HashSet::<u8>::new();
    let _ = app_key("x");
}

#[cfg(test)]
mod tests;
