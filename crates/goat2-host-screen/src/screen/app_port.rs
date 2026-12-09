//! The typed port between the screen-cell host-call dispatcher (P3-S) and the desktop-app
//! engine (P3-U, crate::cua). Frozen once merged: a change needs both lanes' OK (owner ruling).
//!
//! The dispatcher resolves the cell's targetRef/binding, splits tab from app calls, enforces
//! the per-cell call cap and reports effects back to the cell. An [AppEngine] only executes one
//! already-routed app method. The mapping from [AppMethod] + args to cua-driver tool arguments
//! lives inside the implementation (P3-U), not here.
//!
//! Effect rule (owner): [Effect::Unknown] is treated exactly like [Effect::Started] everywhere.
//! Only [Effect::NotSent] may be reported to the cell as nothingSent, and nothing is ever
//! retried automatically unless it is NotSent. Implementations map driver "unverifiable" and
//! timeouts to Unknown, "refused" / dispatched:false to NotSent.

use async_trait::async_trait;
use goat2_contracts::{RunId, ThreadId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Every app method the screen cell sends (crates/goat2-screen-cell/src/prelude.js, exported
/// low-level list and the app surface). Serde names are the JS wire names. No app method the
/// cell sends is ever answered as unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppMethod {
    ListApps,
    ListWindows,
    /// Refused NotSent by the engine (v1 manifest excludes menu_bar_extras).
    ListMenuBarExtras,
    BindApp,
    LaunchApp,
    BringToFront,
    /// Host-side lease/foreground end; no driver call.
    EndForeground,
    GetWindowState,
    GetAccessibilityTree,
    VerifyState,
    Screenshot,
    Click,
    RightClick,
    /// move_cursor where the driver supports it, else a typed unsupported refusal (NotSent).
    Hover,
    Drag,
    Scroll,
    TypeText,
    PressKey,
    SetValue,
    SelectText,
    InvokeMenu,
    /// `app.waitFor`: a verify_state condition, an element gone, or a hidden window (v1
    /// `DesktopWait.ts`). A read: nothing is sent to the app.
    WaitFor,
}

impl AppMethod {
    pub const ALL: [AppMethod; 22] = [
        AppMethod::ListApps,
        AppMethod::ListWindows,
        AppMethod::ListMenuBarExtras,
        AppMethod::BindApp,
        AppMethod::LaunchApp,
        AppMethod::BringToFront,
        AppMethod::EndForeground,
        AppMethod::GetWindowState,
        AppMethod::GetAccessibilityTree,
        AppMethod::VerifyState,
        AppMethod::Screenshot,
        AppMethod::Click,
        AppMethod::RightClick,
        AppMethod::Hover,
        AppMethod::Drag,
        AppMethod::Scroll,
        AppMethod::TypeText,
        AppMethod::PressKey,
        AppMethod::SetValue,
        AppMethod::SelectText,
        AppMethod::InvokeMenu,
        AppMethod::WaitFor,
    ];

    pub fn wire_name(self) -> &'static str {
        match self {
            AppMethod::ListApps => "list_apps",
            AppMethod::ListWindows => "list_windows",
            AppMethod::ListMenuBarExtras => "list_menu_bar_extras",
            AppMethod::BindApp => "bind_app",
            AppMethod::LaunchApp => "launch_app",
            AppMethod::BringToFront => "bring_to_front",
            AppMethod::EndForeground => "end_foreground",
            AppMethod::GetWindowState => "get_window_state",
            AppMethod::GetAccessibilityTree => "get_accessibility_tree",
            AppMethod::VerifyState => "verify_state",
            AppMethod::Screenshot => "screenshot",
            AppMethod::Click => "click",
            AppMethod::RightClick => "right_click",
            AppMethod::Hover => "hover",
            AppMethod::Drag => "drag",
            AppMethod::Scroll => "scroll",
            AppMethod::TypeText => "type_text",
            AppMethod::PressKey => "press_key",
            AppMethod::SetValue => "set_value",
            AppMethod::SelectText => "select_text",
            AppMethod::InvokeMenu => "invoke_menu",
            AppMethod::WaitFor => "wait_for",
        }
    }

    pub fn from_wire(name: &str) -> Option<AppMethod> {
        AppMethod::ALL.into_iter().find(|m| m.wire_name() == name)
    }

    /// Whether the method can change what the person sees or the app's state.
    pub fn is_effecting(self) -> bool {
        matches!(
            self,
            AppMethod::LaunchApp
                | AppMethod::BringToFront
                | AppMethod::EndForeground
                | AppMethod::Click
                | AppMethod::RightClick
                | AppMethod::Hover
                | AppMethod::Drag
                | AppMethod::Scroll
                | AppMethod::TypeText
                | AppMethod::PressKey
                | AppMethod::SetValue
                | AppMethod::SelectText
                | AppMethod::InvokeMenu
        )
    }
}

/// Whether an input could have reached the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Certain that nothing reached the app. The only value reported as nothingSent.
    NotSent,
    Started,
    /// The engine cannot tell. Treated exactly like Started: never nothingSent, never retried.
    Unknown,
}

impl Effect {
    pub fn may_have_landed(self) -> bool {
        !matches!(self, Effect::NotSent)
    }
}

/// The window a bound app target refers to, as recorded by the dispatcher at bind time and
/// passed to the engine untouched on every later call for that target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppBinding {
    pub pid: i64,
    pub window_id: u64,
}

impl AppBinding {
    /// True when bound to an actual window (`window_id > 0`); false for a macOS windowless
    /// app handle (`window_id == 0`, C2).
    pub fn has_window(&self) -> bool {
        self.window_id > 0
    }

    /// True for a macOS windowless app handle (`window_id == 0`, C2).
    pub fn is_windowless(&self) -> bool {
        self.window_id == 0
    }
}

/// The cell's effective limits that shape a reply (the run's request after defaults and
/// caps). The engine sizes observations and screenshot metadata from them as v1 does
/// (observationReplyBudget, withScreenshotTiming); the host still refuses a reply value
/// larger than return_bytes (reply_too_large), so an engine that ignores them fails loudly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppLimits {
    pub tree_bytes: u32,
    pub return_bytes: u32,
    /// The cell's image budget: one image larger than this, or images whose running total
    /// in the cell would exceed it, are refused image_too_large (the reply's effect kept).
    pub image_bytes: u32,
}

impl Default for AppLimits {
    fn default() -> Self {
        AppLimits {
            tree_bytes: goat2_contracts::screen_run::SCREEN_TREE_BYTES,
            return_bytes: goat2_contracts::screen_run::SCREEN_RETURN_BYTES,
            image_bytes: goat2_contracts::screen_run::SCREEN_IMAGE_BYTES,
        }
    }
}

/// Who is calling, for which bound window, and until when. One per host call from the cell.
#[derive(Debug, Clone)]
pub struct AppCallCtx {
    pub thread: ThreadId,
    pub run_id: RunId,
    pub turn_id: String,
    pub cell_id: String,
    pub call_id: u64,
    /// None before a target is bound (list_apps, list_windows, bind_app, launch_app).
    pub binding: Option<AppBinding>,
    /// The exact targetRef the cell sent, after the host accepted it (None for targetless
    /// calls). A label only: the engine may copy it into observations and element refs
    /// (targetId = its id, v1 shapes) but ctx.binding stays the only window identity. Its
    /// generation can be older than the newest the engine returned; the engine decides whether
    /// that is still valid (stale_reference, NotSent).
    pub target_ref: Option<Value>,
    /// The cell's effective tree and return limits, set on every call.
    pub limits: AppLimits,
    /// Server-provided binding hints for the current turn (derived only from validated
    /// `ComposerContextRecord`s).
    pub binding_hints: super::ScreenBindingHints,
    /// The engine must give up (and report the effect honestly) by this instant.
    pub deadline: tokio::time::Instant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppReply {
    pub value: Value,
    pub effect: Effect,
    /// A screenshot taken by this call, outside value and return_bytes (v1 reply.image).
    pub image: Option<AppImage>,
}

pub use goat2_host_api::app_image::{APP_IMAGE_MIME_TYPES, APP_IMAGE_REF_MAX, AppImage};

/// Bounded, PII-zero driver refusal code token (`^[a-z][a-z0-9_]{1,63}$`).
///
/// Enforces a strict ASCII lowercase snake_case identifier (2..=64 bytes) so arbitrary runtime
/// text (window titles, typed secrets, localized messages, spaces, uppercase, or Unicode) can
/// never cross the screen boundary.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SafeRefusalCode(String);

impl SafeRefusalCode {
    pub const UNKNOWN: &'static str = "driver_refused_unknown";

    /// Parses a strict `^[a-z][a-z0-9_]{1,63}$` refusal token; returns `None` on any violation.
    pub fn parse(raw: &str) -> Option<Self> {
        let bytes = raw.as_bytes();
        if bytes.len() < 2 || bytes.len() > 64 {
            return None;
        }
        if !bytes[0].is_ascii_lowercase() {
            return None;
        }
        if !bytes[1..]
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
        {
            return None;
        }
        Some(Self(raw.to_owned()))
    }

    pub fn unknown() -> Self {
        Self(Self::UNKNOWN.to_owned())
    }

    /// Parses `raw`, falling back to `driver_refused_unknown` if it violates the token grammar.
    pub fn parse_or_unknown(raw: &str) -> Self {
        Self::parse(raw).unwrap_or_else(Self::unknown)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl AsRef<str> for SafeRefusalCode {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Display for SafeRefusalCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A refusal or failure from the app engine.
///
/// Owner rule: the text goes to logs and UI and must never carry secrets or typed text. A
/// redactor cannot recognise ordinary typed text, so the port makes it impossible instead:
/// code, message and next step are compile-time strings (&'static str) and the fields are
/// private, so no driver output, window title, element name or typed value can enter them.
/// An engine that wants to say more picks a more specific static code and message.
///
/// Runtime text does not compile:
///
/// ```compile_fail
/// use goat2_host::screen::app_port::{AppError, Effect};
/// let typed = String::from("confidential meeting notes");
/// let _ = AppError::new("type_failed", &typed, Effect::Unknown);
/// ```
/// Structured summary of an alternate live on-screen window on the same PID returned alongside
/// fail-closed `window_gone` / ghost-window refusals (`CUA-N1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateWindow {
    pub window_id: u64,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppError {
    code: &'static str,
    message: &'static str,
    effect: Effect,
    next_step: Option<&'static str>,
    raw_code: Option<SafeRefusalCode>,
    refused: Option<&'static str>,
    detail: Option<SafeRefusalCode>,
    recovery_action: Option<&'static str>,
    retry_after_ms: Option<u64>,
    candidate_windows: Vec<CandidateWindow>,
}

impl AppError {
    pub fn new(code: &'static str, message: &'static str, effect: Effect) -> Self {
        AppError {
            code,
            message,
            effect,
            next_step: None,
            raw_code: None,
            refused: None,
            detail: None,
            recovery_action: None,
            retry_after_ms: None,
            candidate_windows: Vec::new(),
        }
    }

    pub fn with_next_step(mut self, next_step: &'static str) -> Self {
        self.next_step = Some(next_step);
        self
    }

    pub fn with_raw_code(mut self, raw_code: SafeRefusalCode) -> Self {
        self.raw_code = Some(raw_code);
        self
    }

    pub fn with_refused(mut self, refused: &'static str) -> Self {
        self.refused = Some(refused);
        self
    }

    pub fn with_detail(mut self, detail: SafeRefusalCode) -> Self {
        self.detail = Some(detail);
        self
    }

    pub fn with_recovery_action(mut self, recovery_action: &'static str) -> Self {
        self.recovery_action = Some(recovery_action);
        self
    }

    pub fn with_retry_after_ms(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    pub fn with_candidate_windows(mut self, candidate_windows: Vec<CandidateWindow>) -> Self {
        self.candidate_windows = candidate_windows;
        self
    }

    /// Stable machine code, e.g. computer_use_permission_missing, unsupported, stale_reference.
    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn message(&self) -> &'static str {
        self.message
    }

    pub fn effect(&self) -> Effect {
        self.effect
    }

    pub fn next_step(&self) -> Option<&'static str> {
        self.next_step
    }

    pub fn raw_code(&self) -> Option<&SafeRefusalCode> {
        self.raw_code.as_ref()
    }

    pub fn refused(&self) -> Option<&'static str> {
        self.refused
    }

    pub fn detail(&self) -> Option<&SafeRefusalCode> {
        self.detail.as_ref()
    }

    pub fn recovery_action(&self) -> Option<&'static str> {
        self.recovery_action
    }

    pub fn retry_after_ms(&self) -> Option<u64> {
        self.retry_after_ms
    }

    pub fn candidate_windows(&self) -> &[CandidateWindow] {
        &self.candidate_windows
    }

    /// nothingSent for the cell: true only when the engine is certain.
    pub fn nothing_sent(&self) -> bool {
        !self.effect.may_have_landed()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppReadiness {
    Ready,
    /// e.g. computer_use_permission_missing / computer_use_identity_unverified with a next step
    /// the person can act on. Static text for the same reason as [AppError].
    NotReady {
        code: &'static str,
        next_step: &'static str,
    },
}

/// Structured reason explaining why `screen.app()` is or is not available on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppAvailabilityReason {
    Ready,
    DisabledInSettings,
    EmergencyStopped,
    PausedByHumanInput,
    HelperUnreachable,
    PermissionMissing,
    IdentityUnverified,
    DriverUnavailable,
    DriverStopUnconfirmed,
}

/// Structured diagnostic snapshot for `screen.app()` availability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppAvailabilityDiagnostic {
    pub available: bool,
    pub reason: AppAvailabilityReason,
    pub code: String,
    pub message: String,
    pub next_step: Option<String>,
}

impl AppAvailabilityDiagnostic {
    /// Maps a coarse [AppReadiness] value into a structured availability diagnostic.
    pub fn from_readiness(readiness: &AppReadiness) -> Self {
        match readiness {
            AppReadiness::Ready => Self {
                available: true,
                reason: AppAvailabilityReason::Ready,
                code: "ready".to_owned(),
                message: "Desktop app automation is ready.".to_owned(),
                next_step: None,
            },
            AppReadiness::NotReady { code, next_step } => {
                let reason = match *code {
                    "computer_use_disabled" => AppAvailabilityReason::DisabledInSettings,
                    "computer_use_emergency_stopped" => AppAvailabilityReason::EmergencyStopped,
                    "screen_paused" => AppAvailabilityReason::PausedByHumanInput,
                    "computer_use_helper_unreachable" => AppAvailabilityReason::HelperUnreachable,
                    "computer_use_permission_missing" | "computer_use_permission_pending" => {
                        AppAvailabilityReason::PermissionMissing
                    }
                    "computer_use_identity_unverified" => AppAvailabilityReason::IdentityUnverified,
                    "driver_stop_unconfirmed" => AppAvailabilityReason::DriverStopUnconfirmed,
                    _ => AppAvailabilityReason::DriverUnavailable,
                };
                Self {
                    available: false,
                    reason,
                    code: (*code).to_owned(),
                    message: (*next_step).to_owned(),
                    next_step: Some((*next_step).to_owned()),
                }
            }
        }
    }
}

/// Live computer-use activity and safety state exposed to the desktop shell and lifecycle routes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CuaActivityState {
    pub active: bool,
    pub emergency_stopped: bool,
    pub session_locked: bool,
    pub escape_tap_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_error: Option<super::audit_error::AuditErrorCode>,
}

/// Reason a conversation turn ended, forwarded to computer-use cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndReason {
    Stop,
    Interrupt,
    SubagentStop,
}

#[async_trait]
pub trait AppEngine: Send + Sync {
    /// Cheap and side-effect free. Asked before a cell's first app call and for screen_run's
    /// not-ready answer.
    async fn readiness(&self, thread: &ThreadId) -> AppReadiness;

    /// Returns `true` when `thread` is in read-only Plan mode.
    async fn is_plan_mode(&self, _thread: &ThreadId) -> bool {
        false
    }

    /// Execute one routed app method.
    ///
    /// args is the cell's own argument object, passed through untouched except that the
    /// dispatcher removes targetRef (resolved into ctx.binding) and the cell-only debug flag.
    /// Everything else the cell attached stays, including its observation id (for example
    /// baseObservationId, needed to turn an element ref into a driver element token) and the
    /// requested delivery mode (background or foreground). The dispatcher has already checked
    /// the binding; the engine still refuses anything it cannot verify.
    async fn call(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        args: Value,
    ) -> Result<AppReply, AppError>;

    /// Preflights a grouped desktop input batch (`Promise.all`) before any member is dispatched.
    /// Returns `Some(errors)` keyed by `call_id` if any member is refused so the entire group is
    /// rejected atomically (the failing call with its error, all siblings with `not_run`), or
    /// `None` if every member passed preflight.
    async fn preflight_batch(
        &self,
        _calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<(u64, AppError)>> {
        None
    }

    /// Optional fast-path for a preflighted same-target `Promise.all` group of `PressKey` calls
    /// (C3). Returns `Some(outcomes)` (one per input call in exact order) when executed as a
    /// single batched driver RPC (`run_steps`), or `None` to fall back to sequential `call(...)`.
    async fn call_press_key_batch(
        &self,
        _calls: &[(AppCallCtx, Value)],
    ) -> Option<Vec<Result<AppReply, AppError>>> {
        None
    }

    /// Immediately halts all active computer-use sessions and leases across all threads on this
    /// machine (physical Esc / Stop all) and requires explicit human resume. Returns affected threads.
    async fn emergency_stop_all(&self, _reason: &str) -> Vec<ThreadId> {
        Vec::new()
    }

    /// Explicitly resumes computer use after an emergency stop.
    async fn resume_emergency_stop(&self) -> bool {
        false
    }

    /// Returns a structured diagnostic describing why `screen.app()` is or is not available.
    async fn availability_diagnostic(&self, thread: &ThreadId) -> AppAvailabilityDiagnostic {
        AppAvailabilityDiagnostic::from_readiness(&self.readiness(thread).await)
    }

    /// Updates the agent-requested native cursor visibility within host settings (`screen.cursor.setEnabled`).
    async fn set_agent_cursor_enabled(&self, _enabled: bool) -> bool {
        false
    }

    /// Whether host settings currently permit showing the native agent cursor (`showAgentCursor` ceiling).
    fn host_cursor_allowed(&self) -> bool {
        true
    }

    /// Whether the native agent cursor is currently effectively enabled on this engine
    /// (accounting for both host `showAgentCursor` ceiling and agent/multi-run overlay state).
    fn effective_cursor_enabled(&self) -> bool {
        self.host_cursor_allowed()
    }

    /// Current host-wide computer-use emergency stop control state.
    fn control_state(&self) -> goat2_contracts::ComputerUseControlState {
        goat2_contracts::ComputerUseControlState::default()
    }

    /// Attaches a live observer invoked whenever host-wide computer-use emergency stop state changes.
    fn set_control_state_observer(
        &self,
        _observer: std::sync::Arc<dyn Fn(goat2_contracts::ComputerUseControlState) + Send + Sync>,
    ) {
    }

    /// Attaches the host-owned agent cursor phase tracker for live cursor snapshot emissions.
    fn set_cursor_phases(&self, _phases: crate::cursor::ScreenCursorPhases) {}

    /// Attaches both `CursorHub`'s native overlay sink and its `ScreenCursorPhases` tracker.
    fn attach_cursor_hub(
        self: std::sync::Arc<Self>,
        _hub: &std::sync::Arc<crate::cursor::CursorHub>,
        phases: crate::cursor::ScreenCursorPhases,
    ) {
        self.set_cursor_phases(phases);
    }

    /// Hide and forget any app-engine-tracked cursor targets belonging to `thread_id`.
    fn clear_thread_cursors(&self, _thread_id: &str) {}

    /// Hide and clear any app-engine native overlay still belonging to a finished `run_id`
    /// (including bind-only, launch-only, or post-screenshot overlays with no live phase entry).
    fn finish_cursor_run(&self, _run_id: &str) {}

    /// Notifies the engine of OS session lock/unlock (or wake / user-did-become-active) transitions.
    async fn on_session_lock(&self, _locked: bool, _reasons: &[String]) {}

    /// Invalidates any cached readiness probe result so the next check re-probes live.
    fn invalidate_readiness(&self) {}

    /// Live snapshot of computer-use activity and safety state.
    fn cua_activity_state(&self) -> CuaActivityState {
        CuaActivityState::default()
    }

    /// Subscribes to live computer-use activity and safety state transitions.
    fn watch_cua_activity(&self) -> Option<tokio::sync::watch::Receiver<CuaActivityState>> {
        None
    }

    /// Updates whether the active helper/host has Input Monitoring for physical Esc emergency stop.
    fn update_escape_tap_available(&self, _available: bool) {}

    /// Notifies the engine that a turn ended so it can deterministically drain held inputs,
    /// leases, and native cursors. Stale `turn_rank` values older than a newer already-ended turn
    /// for `session_key` must be ignored.
    async fn on_turn_ended(&self, _session_key: &str, _turn_rank: u64, _reason: TurnEndReason) {}

    /// Host shutdown: stop every process the engine started (drivers, helper services and their
    /// children). The host bounds the call; an engine that starts nothing keeps the default.
    async fn shutdown(&self) {}
}

/// Scripted app engine for P3-S dispatcher tests. Not used by production code.
#[doc(hidden)]
pub mod fake {
    use super::*;
    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;

    #[derive(Debug, Clone)]
    pub struct FakeCall {
        pub ctx: AppCallCtx,
        pub method: AppMethod,
        pub args: Value,
    }

    struct State {
        not_ready: Option<(&'static str, &'static str)>,
        scripted: HashMap<AppMethod, VecDeque<Result<AppReply, AppError>>>,
        preflight_batches: VecDeque<Option<Vec<(u64, AppError)>>>,
        bump_target: std::collections::HashSet<AppMethod>,
        calls: Vec<FakeCall>,
        turn_ended_calls: Vec<(String, u64, TurnEndReason)>,
        host_cursor_allowed: bool,
        agent_cursor_enabled: bool,
        shutdowns: usize,
    }

    impl Default for State {
        fn default() -> Self {
            Self {
                not_ready: None,
                scripted: HashMap::new(),
                preflight_batches: VecDeque::new(),
                bump_target: std::collections::HashSet::new(),
                calls: Vec::new(),
                turn_ended_calls: Vec::new(),
                host_cursor_allowed: true,
                agent_cursor_enabled: true,
                shutdowns: 0,
            }
        }
    }

    /// Answers scripted results per method in order. Unscripted calls succeed with an empty
    /// object and Started (effecting methods) or NotSent (reads).
    #[derive(Default)]
    pub struct FakeApp {
        state: Mutex<State>,
    }

    impl FakeApp {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn set_not_ready(&self, code: &'static str, next_step: &'static str) {
            self.state.lock().unwrap().not_ready = Some((code, next_step));
        }

        pub fn set_ready(&self) {
            self.state.lock().unwrap().not_ready = None;
        }

        pub fn push(&self, method: AppMethod, result: Result<AppReply, AppError>) {
            self.state
                .lock()
                .unwrap()
                .scripted
                .entry(method)
                .or_default()
                .push_back(result);
        }

        pub fn reply(&self, method: AppMethod, value: Value, effect: Effect) {
            self.push(
                method,
                Ok(AppReply {
                    value,
                    effect,
                    image: None,
                }),
            );
        }

        pub fn reply_with_image(
            &self,
            method: AppMethod,
            value: Value,
            image: AppImage,
            effect: Effect,
        ) {
            self.push(
                method,
                Ok(AppReply {
                    value,
                    effect,
                    image: Some(image),
                }),
            );
        }

        pub fn fail(&self, method: AppMethod, code: &'static str, effect: Effect) {
            self.push(method, Err(AppError::new(code, "fake app failure", effect)));
        }

        pub fn push_preflight_batch(&self, result: Option<Vec<(u64, AppError)>>) {
            self.state
                .lock()
                .unwrap()
                .preflight_batches
                .push_back(result);
        }

        pub fn calls(&self) -> Vec<FakeCall> {
            self.state.lock().unwrap().calls.clone()
        }

        pub fn turn_ended_calls(&self) -> Vec<(String, u64, TurnEndReason)> {
            self.state.lock().unwrap().turn_ended_calls.clone()
        }

        /// For unscripted calls of this method, answer like a v1 observe that followed a
        /// sheet: the value is the observation, carrying ctx.target_ref with its generation
        /// raised by one (NotSent).
        pub fn bump_target_ref(&self, method: AppMethod) {
            self.state.lock().unwrap().bump_target.insert(method);
        }

        pub fn set_host_cursor_allowed(&self, allowed: bool) {
            self.state.lock().unwrap().host_cursor_allowed = allowed;
        }

        pub fn agent_cursor_enabled(&self) -> bool {
            self.state.lock().unwrap().agent_cursor_enabled
        }

        /// How many times the host shut this engine down.
        pub fn shutdowns(&self) -> usize {
            self.state.lock().unwrap().shutdowns
        }
    }

    #[async_trait]
    impl AppEngine for FakeApp {
        async fn shutdown(&self) {
            self.state.lock().unwrap().shutdowns += 1;
        }

        async fn readiness(&self, _thread: &ThreadId) -> AppReadiness {
            match &self.state.lock().unwrap().not_ready {
                Some((code, next_step)) => AppReadiness::NotReady { code, next_step },
                None => AppReadiness::Ready,
            }
        }

        fn host_cursor_allowed(&self) -> bool {
            self.state.lock().unwrap().host_cursor_allowed
        }

        fn effective_cursor_enabled(&self) -> bool {
            let state = self.state.lock().unwrap();
            state.host_cursor_allowed && state.agent_cursor_enabled
        }

        async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
            let mut state = self.state.lock().unwrap();
            state.agent_cursor_enabled = enabled;
            state.host_cursor_allowed && state.agent_cursor_enabled
        }

        async fn on_turn_ended(&self, session_key: &str, turn_rank: u64, reason: TurnEndReason) {
            self.state.lock().unwrap().turn_ended_calls.push((
                session_key.to_owned(),
                turn_rank,
                reason,
            ));
        }

        async fn preflight_batch(
            &self,
            _calls: &[(AppCallCtx, AppMethod, Value)],
        ) -> Option<Vec<(u64, AppError)>> {
            self.state
                .lock()
                .unwrap()
                .preflight_batches
                .pop_front()
                .flatten()
        }

        async fn call(
            &self,
            ctx: AppCallCtx,
            method: AppMethod,
            args: Value,
        ) -> Result<AppReply, AppError> {
            let mut state = self.state.lock().unwrap();
            if let Some((code, next_step)) = state.not_ready {
                return Err(AppError::new(code, "app engine not ready", Effect::NotSent)
                    .with_next_step(next_step));
            }
            let bumped = state
                .bump_target
                .contains(&method)
                .then(|| ctx.target_ref.clone())
                .flatten()
                .map(|mut reference| {
                    let next = reference["generation"].as_u64().unwrap_or(1) + 1;
                    reference["generation"] = Value::from(next);
                    reference
                });
            state.calls.push(FakeCall { ctx, method, args });
            match state
                .scripted
                .get_mut(&method)
                .and_then(VecDeque::pop_front)
            {
                Some(result) => result,
                None if bumped.is_some() => Ok(AppReply {
                    value: serde_json::json!({ "targetRef": bumped }),
                    effect: Effect::NotSent,
                    image: None,
                }),
                None => Ok(AppReply {
                    value: Value::Object(Default::default()),
                    effect: if method.is_effecting() {
                        Effect::Started
                    } else {
                        Effect::NotSent
                    },
                    image: None,
                }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeApp;
    use super::*;
    use serde_json::json;
    use std::collections::BTreeSet;
    use std::time::Duration;

    fn ctx(call_id: u64) -> AppCallCtx {
        AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: ThreadId::new("t"),
            run_id: RunId::new("r"),
            turn_id: "turn".into(),
            cell_id: "cell".into(),
            call_id,
            binding: Some(AppBinding {
                pid: 42,
                window_id: 7,
            }),
            target_ref: None,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
        }
    }

    /// Every app method the prelude exports has a variant, every variant is exported, and every
    /// other exported method is a known tab method, so a new prelude method fails here.
    #[test]
    fn methods_match_the_prelude_export_list() {
        let prelude = include_str!("../../../goat2-screen-cell/src/prelude.js");
        let start = prelude
            .find("...Object.fromEntries([")
            .expect("prelude export list");
        let end = start + prelude[start..].find("].map(").expect("end of export list");
        let exported: BTreeSet<&str> = prelude[start..end].split('\'').skip(1).step_by(2).collect();
        for method in AppMethod::ALL {
            assert!(
                exported.contains(method.wire_name()),
                "{method:?} not exported"
            );
            let json = serde_json::to_value(method).unwrap();
            assert_eq!(json, json!(method.wire_name()));
            assert_eq!(serde_json::from_value::<AppMethod>(json).unwrap(), method);
            assert_eq!(AppMethod::from_wire(method.wire_name()), Some(method));
        }
        let tab_only = [
            "list_tabs",
            "select_tab",
            "open_tab",
            "claim_tab",
            "keep_tab",
            "navigate_tab",
            "reload_tab",
            "back_tab",
            "forward_tab",
            "close_tab",
            "observe",
            "tab_status",
            "read_page",
            "select",
            "fetch_tab",
            "tab_logs",
            "tab_evaluate",
            "tab_dialog",
            "tab_upload",
            "tab_fill_secret",
            "tab_fill_login",
            "tab_fill_card",
            "tab_fill_one_time_code",
            "read_site_note",
            "write_site_note",
        ];
        for name in &exported {
            assert!(
                AppMethod::from_wire(name).is_some()
                    || crate::screen::phone_port::PhoneMethod::from_wire(name).is_some()
                    || tab_only.contains(name),
                "prelude exports {name}, which is neither an AppMethod, PhoneMethod, nor a known tab method"
            );
        }
        assert_eq!(
            exported.len(),
            AppMethod::ALL.len()
                + tab_only.len()
                + crate::screen::phone_port::PhoneMethod::ALL.len()
        );
    }

    #[test]
    fn binding_serializes_as_the_cell_sees_it() {
        assert_eq!(
            serde_json::to_value(AppBinding {
                pid: 42,
                window_id: 7
            })
            .unwrap(),
            json!({"pid": 42, "windowId": 7})
        );
    }

    #[test]
    fn only_not_sent_is_nothing_sent() {
        for (effect, nothing_sent) in [
            (Effect::NotSent, true),
            (Effect::Started, false),
            (Effect::Unknown, false),
        ] {
            assert_eq!(AppError::new("x", "m", effect).nothing_sent(), nothing_sent);
            assert_eq!(effect.may_have_landed(), !nothing_sent);
        }
    }

    #[tokio::test]
    async fn fake_app_answers_each_effect_and_not_ready() {
        let app = FakeApp::new();
        let thread = ThreadId::new("t");
        assert_eq!(app.readiness(&thread).await, AppReadiness::Ready);

        app.reply(AppMethod::Click, json!({"ok": true}), Effect::Started);
        app.fail(AppMethod::Click, "app_busy", Effect::NotSent);
        app.fail(AppMethod::Click, "lost", Effect::Unknown);
        app.fail(AppMethod::Click, "half", Effect::Started);
        let ok = app.call(ctx(1), AppMethod::Click, json!({})).await.unwrap();
        assert_eq!(ok.effect, Effect::Started);
        assert!(
            app.call(ctx(2), AppMethod::Click, json!({}))
                .await
                .unwrap_err()
                .nothing_sent()
        );
        let unknown = app
            .call(ctx(3), AppMethod::Click, json!({}))
            .await
            .unwrap_err();
        assert_eq!(unknown.effect(), Effect::Unknown);
        assert!(!unknown.nothing_sent());
        assert!(
            !app.call(ctx(4), AppMethod::Click, json!({}))
                .await
                .unwrap_err()
                .nothing_sent()
        );

        let read = app
            .call(ctx(5), AppMethod::ListApps, json!({}))
            .await
            .unwrap();
        assert_eq!(read.effect, Effect::NotSent);
        let args = json!({"text": "x", "baseObservationId": "obs-1", "delivery": "background"});
        let input = app
            .call(ctx(6), AppMethod::TypeText, args.clone())
            .await
            .unwrap();
        assert_eq!(input.effect, Effect::Started);
        let calls = app.calls();
        assert_eq!(calls.len(), 6);
        assert_eq!(calls[5].args, args, "args reach the engine untouched");
        assert_eq!(
            calls[5].ctx.binding,
            Some(AppBinding {
                pid: 42,
                window_id: 7
            })
        );

        app.set_not_ready("computer_use_permission_missing", "Grant Accessibility");
        assert!(matches!(
            app.readiness(&thread).await,
            AppReadiness::NotReady { .. }
        ));
        let error = app
            .call(ctx(7), AppMethod::Click, json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "computer_use_permission_missing");
        assert!(error.nothing_sent());
        assert_eq!(error.next_step(), Some("Grant Accessibility"));
        assert_eq!(
            app.calls().len(),
            6,
            "a not-ready call never reaches the app"
        );
        app.set_ready();
        assert_eq!(app.readiness(&thread).await, AppReadiness::Ready);
    }

    #[test]
    fn safe_refusal_code_rejects_pii_and_non_token_strings() {
        for valid in [
            "future_unknown_code_xyz",
            "window_not_key",
            "a1",
            "x_0_9_z",
            &"a".repeat(64),
        ] {
            let parsed = SafeRefusalCode::parse(valid).expect("valid token");
            assert_eq!(parsed.as_str(), valid);
            assert_eq!(SafeRefusalCode::parse_or_unknown(valid).as_str(), valid);
        }
        for invalid in [
            "",
            "a",
            &"a".repeat(65),
            "my secret password",
            "KakaoTalk - 홍길동",
            "비밀번호",
            "MySecretCode",
            "POINTER_BUSY",
            "1leading_digit",
            "_leading_underscore",
            "has-hyphen",
            "has.dot",
            "has:colon",
            "has/slash",
            "line1\nline2",
            "tab\tchar",
        ] {
            assert_eq!(
                SafeRefusalCode::parse(invalid),
                None,
                "must reject PII/invalid token: {invalid:?}"
            );
            assert_eq!(
                SafeRefusalCode::parse_or_unknown(invalid).as_str(),
                SafeRefusalCode::UNKNOWN,
                "must normalize invalid token to driver_refused_unknown: {invalid:?}"
            );
        }
    }
}
