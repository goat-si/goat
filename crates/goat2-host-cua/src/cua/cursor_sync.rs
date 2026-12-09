//! Host-owned native agent cursor synchronization and fail-closed screenshot hide protocol.
//!
//! The host initializes the driver cursor session (`goat-host`) with the pinned native cursor
//! theme (`goat.default`) and motion policy (`signature_arc` + `steady` timing) whenever a
//! computer-use driver starts, and re-applies typed cursor updates when host settings change.
//! Agents may only request showing or hiding the cursor within the host's `showAgentCursor`
//! setting; they cannot override theme or motion.
//!
//! Before every screenshot capture, the host explicitly hides the native agent cursor via
//! `set_agent_cursor_enabled(false)` and verifies positive confirmation by decoding
//! `structuredContent` as `cua_driver_contract::SetAgentCursorEnabledOutput` with
//! `enabled == false`. If hiding fails, times out, or returns an unconfirmed response, capture
//! fails closed so a screenshot is never taken with an unconfirmed visible agent cursor.

use std::future::Future;
use std::time::Duration;

use async_trait::async_trait;
use cua_driver_contract::{
    CursorBadgeSelection, CursorMotionSelection, CursorMotionStyle, CursorMotionTiming,
    CursorReducedMotion, CursorThemeSelection, SetAgentCursorBadgeInput,
    SetAgentCursorEnabledInput, SetAgentCursorEnabledOutput, SetAgentCursorMotionInput,
    SetAgentCursorThemeInput, StartSessionInput, ToolInput,
};
use goat2_contracts::{CursorNameLabel, HostSettings};
use serde_json::Value;

use super::driver::{CuaDriver, EnvelopeReply, is_driver_connection_lost};
use crate::screen::app_port::{AppError, Effect};

mod host_frames;

pub use host_frames::{
    FrameOutcome, HostCursorEmitter, HostCursorFrame, HostCursorTransport, emit_host_cursor_frame,
    forget_all_host_cursors, forget_host_cursor,
};

/// Host-owned driver cursor session prefix/default label passed on `start_session` and all cursor
/// tool calls. Live engine generations scope this to `goat-host-<generation>` (`DF-704`).
pub const HOST_CURSOR_SESSION: &str = "goat-host";

/// Returns the generation-scoped host cursor session label (`goat-host-<generation>`).
/// Generation `0` falls back to `HOST_CURSOR_SESSION` (`"goat-host"`).
pub fn host_cursor_session_for_generation(generation: u64) -> String {
    if generation == 0 {
        HOST_CURSOR_SESSION.to_owned()
    } else {
        format!("{HOST_CURSOR_SESSION}-{generation}")
    }
}

/// Strictly bounded list of driver refusal codes representing a dead/ended host session that may
/// be revived via `start_session` (or, if revival fails and no other thread is in flight, recycled).
///
/// `DF-704` Step 3: strictly excludes protocol errors (`session_required`,
/// `transport_lease_required`) — recycling on protocol errors risks infinite loops — and security
/// revocations (`session_revoked`).
pub const SESSION_DEAD_CODES: &[&str] = &[
    "session_ended",
    "session_not_started",
    "session_unavailable",
];

/// True when `code` is in [SESSION_DEAD_CODES] (case-insensitive).
pub fn is_session_dead_code(code: &str) -> bool {
    let lower = code.trim().to_ascii_lowercase();
    SESSION_DEAD_CODES.contains(&lower.as_str())
}

/// True ONLY when a driver error/refusal envelope reports a true dead-session code from
/// [SESSION_DEAD_CODES]. Protocol errors (`session_required`, `transport_lease_required`) and
/// security revocations (`session_revoked`) always return `false`.
pub fn is_session_dead_envelope(envelope: &Value) -> bool {
    let result_obj = envelope.get("result").and_then(Value::as_object);
    let is_result_error = result_obj
        .and_then(|r| r.get("isError"))
        .and_then(Value::as_bool)
        == Some(true);
    let has_rpc_error = envelope.get("error").is_some();
    if !is_result_error && !has_rpc_error {
        return false;
    }
    let payload = result_obj
        .and_then(extract_result_json_object)
        .or_else(|| {
            envelope
                .get("error")
                .and_then(|e| e.get("data"))
                .filter(|v| v.is_object())
                .cloned()
        })
        .or_else(|| envelope.get("error").filter(|v| v.is_object()).cloned());
    let Some(obj) = payload.as_ref().and_then(Value::as_object) else {
        return false;
    };
    let code = obj
        .get("refusal")
        .and_then(Value::as_object)
        .and_then(|r| r.get("code"))
        .and_then(Value::as_str)
        .or_else(|| obj.get("code").and_then(Value::as_str));
    code.is_some_and(is_session_dead_code)
}
/// Host-pinned native cursor theme identifier. Agents cannot override this theme.
pub const HOST_CURSOR_THEME_ID: &str = "goat.default";
/// Host-pinned native cursor trajectory style. Agents cannot override motion style.
pub const HOST_CURSOR_MOTION_STYLE: &str = "signature_arc";
/// Host-pinned native cursor timing curve. Agents cannot override motion timing.
pub const HOST_CURSOR_MOTION_TIMING: &str = "steady";
/// Host-pinned reduced-motion policy (`auto` follows the operating system setting).
pub const HOST_CURSOR_REDUCED_MOTION: &str = "auto";
/// Bounded grace period for restoring the cursor overlay after a screenshot finishes.
pub const CURSOR_RESTORE_TIMEOUT: Duration = Duration::from_secs(2);

/// Effective host cursor configuration applied to the native computer-use driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCursorConfig {
    pub show_agent_cursor: bool,
    pub cursor_name_label: CursorNameLabel,
    pub cursor_window_border: bool,
    pub agent_cursor_enabled: bool,
    pub active_bots: usize,
    pub waiting_for_user: bool,
}

impl Default for HostCursorConfig {
    fn default() -> Self {
        Self {
            show_agent_cursor: true,
            cursor_name_label: CursorNameLabel::Minimal,
            cursor_window_border: true,
            agent_cursor_enabled: true,
            active_bots: 1,
            waiting_for_user: false,
        }
    }
}

impl HostCursorConfig {
    /// Builds cursor configuration from persisted host settings.
    pub fn from_host_settings(settings: &HostSettings) -> Self {
        Self {
            show_agent_cursor: settings.show_agent_cursor,
            cursor_name_label: settings.cursor_name_label,
            cursor_window_border: settings.cursor_window_border,
            ..Self::default()
        }
    }

    /// Updates host-owned fields from a live `HostSettings` snapshot while preserving runtime
    /// agent toggle and bot badge counts.
    pub fn apply_host_settings(&mut self, settings: &HostSettings) {
        self.show_agent_cursor = settings.show_agent_cursor;
        self.cursor_name_label = settings.cursor_name_label;
        self.cursor_window_border = settings.cursor_window_border;
    }

    /// Whether the native cursor overlay should currently be enabled on the driver.
    pub fn effective_enabled(&self) -> bool {
        self.show_agent_cursor && self.agent_cursor_enabled
    }

    /// Whether the driver's cursor name badge should be displayed.
    ///
    /// In `minimal` mode, the badge appears only when two or more bots are active or when a bot
    /// is waiting for the person. In `always` mode, the badge is always shown.
    pub fn show_session_label(&self) -> bool {
        match self.cursor_name_label {
            CursorNameLabel::Always => true,
            CursorNameLabel::Minimal => self.active_bots >= 2 || self.waiting_for_user,
        }
    }

    /// Always returns the host-pinned theme identifier.
    pub fn theme_id(&self) -> &'static str {
        HOST_CURSOR_THEME_ID
    }

    /// Always returns the host-pinned motion style.
    pub fn motion_style(&self) -> &'static str {
        HOST_CURSOR_MOTION_STYLE
    }

    /// Always returns the host-pinned motion timing.
    pub fn motion_timing(&self) -> &'static str {
        HOST_CURSOR_MOTION_TIMING
    }
}

/// Builds the typed `start_session` payload so cursor theme, motion, and badge are applied before
/// the native cursor is ever drawn.
pub fn start_session_input(config: &HostCursorConfig) -> StartSessionInput {
    start_session_input_for(config, HOST_CURSOR_SESSION)
}

/// Like [start_session_input], scoped to an explicit session label (`goat-host-<generation>`).
pub fn start_session_input_for(config: &HostCursorConfig, session: &str) -> StartSessionInput {
    StartSessionInput {
        session: Some(session.to_owned()),
        capture_scope: None,
        cursor_theme: Some(CursorThemeSelection {
            theme_id: config.theme_id().to_owned(),
            reduced_motion: CursorReducedMotion::Auto,
        }),
        cursor_motion: Some(CursorMotionSelection {
            style: Some(CursorMotionStyle::SignatureArc),
            timing: Some(CursorMotionTiming::Steady),
            ..CursorMotionSelection::default()
        }),
        cursor_badge: Some(CursorBadgeSelection {
            show_session_label: Some(config.show_session_label()),
        }),
    }
}

/// Builds the typed `set_agent_cursor_theme` input for the host cursor session.
pub fn cursor_theme_input(config: &HostCursorConfig) -> SetAgentCursorThemeInput {
    cursor_theme_input_for(config, HOST_CURSOR_SESSION)
}

/// Like [cursor_theme_input], scoped to an explicit session label.
pub fn cursor_theme_input_for(
    config: &HostCursorConfig,
    session: &str,
) -> SetAgentCursorThemeInput {
    SetAgentCursorThemeInput {
        session: session.to_owned(),
        theme_id: config.theme_id().to_owned(),
        reduced_motion: CursorReducedMotion::Auto,
    }
}

/// Builds the typed `set_agent_cursor_motion` input for the host cursor session.
pub fn cursor_motion_input(config: &HostCursorConfig) -> SetAgentCursorMotionInput {
    cursor_motion_input_for(config, HOST_CURSOR_SESSION)
}

/// Like [cursor_motion_input], scoped to an explicit session label.
pub fn cursor_motion_input_for(
    _config: &HostCursorConfig,
    session: &str,
) -> SetAgentCursorMotionInput {
    SetAgentCursorMotionInput {
        session: session.to_owned(),
        style: Some(CursorMotionStyle::SignatureArc),
        timing: Some(CursorMotionTiming::Steady),
        effects: None,
        start_handle: None,
        end_handle: None,
        arc_size: None,
        arc_flow: None,
        spring: None,
        glide_duration_ms: None,
        dwell_after_click_ms: None,
        idle_hide_ms: None,
        turn_radius: None,
    }
}

/// Builds the typed `set_agent_cursor_badge` input for the host cursor session.
pub fn cursor_badge_input(config: &HostCursorConfig) -> SetAgentCursorBadgeInput {
    cursor_badge_input_for(config, HOST_CURSOR_SESSION)
}

/// Like [cursor_badge_input], scoped to an explicit session label.
pub fn cursor_badge_input_for(
    config: &HostCursorConfig,
    session: &str,
) -> SetAgentCursorBadgeInput {
    SetAgentCursorBadgeInput {
        session: session.to_owned(),
        show_session_label: config.show_session_label(),
    }
}

/// Builds the typed `set_agent_cursor_enabled` input for the host cursor session.
pub fn cursor_enabled_input(enabled: bool) -> SetAgentCursorEnabledInput {
    cursor_enabled_input_for(enabled, HOST_CURSOR_SESSION)
}

/// Like [cursor_enabled_input], scoped to an explicit session label.
pub fn cursor_enabled_input_for(enabled: bool, session: &str) -> SetAgentCursorEnabledInput {
    SetAgentCursorEnabledInput {
        session: session.to_owned(),
        enabled,
    }
}

/// Ensures a forwarded driver tool argument object carries `"session": HOST_CURSOR_SESSION`
/// when `"session"` is absent, so input, launch, observe, and cursor control calls all operate
/// on the same host cursor session. Non-object values are returned untouched.
pub fn with_cursor_session(args: Value) -> Value {
    with_cursor_session_for(args, HOST_CURSOR_SESSION)
}

/// Like [with_cursor_session], using an explicit generation-scoped session label.
pub fn with_cursor_session_for(mut args: Value, session: &str) -> Value {
    if let Some(map) = args.as_object_mut() {
        map.entry("session")
            .or_insert_with(|| Value::String(session.to_owned()));
    }
    args
}

/// Result of initializing the host cursor session on driver startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorStartOutcome {
    pub ok: bool,
    pub transport_lost: bool,
}

/// Result of pushing host cursor settings to the native driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSyncOutcome {
    pub theme_ok: bool,
    pub motion_ok: bool,
    pub badge_ok: bool,
    pub enabled_ok: bool,
    /// True when the driver explicitly settled with `facility_unavailable` for
    /// `macos_cursor_overlay` (e.g. `cua-driver mcp --direct --embedded` on macOS, where no native
    /// agent cursor overlay can exist in the process).
    pub overlay_unavailable: bool,
    pub transport_lost: bool,
    /// True when any cursor RPC returned a dead-session refusal from [SESSION_DEAD_CODES].
    pub session_dead: bool,
}

impl CursorSyncOutcome {
    pub fn all_ok(self) -> bool {
        self.theme_ok && self.motion_ok && self.badge_ok && self.enabled_ok && !self.transport_lost
    }

    /// True when the cursor state is settled for this driver generation (either applied cleanly
    /// or proven unavailable for the lifetime of this driver process) so callers should cache it
    /// instead of re-sending failing cursor RPCs on every call.
    pub fn settled_for_cache(self) -> bool {
        (self.enabled_ok || self.overlay_unavailable) && !self.transport_lost && !self.session_dead
    }
}

/// Classification of the driver's response to `set_agent_cursor_enabled(false)` before a screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorHideConfirmation {
    /// Driver settled cleanly and positively confirmed `SetAgentCursorEnabledOutput { enabled: false }`.
    Hidden,
    /// Driver settled with explicit refusal `facility_unavailable` for `macos_cursor_overlay`,
    /// proving no native agent cursor overlay exists or can be drawn by this driver process.
    OverlayUnavailable,
    /// Any timeout, transport loss, local refusal, other error, malformed payload, or `enabled: true`.
    Unconfirmed,
}

/// Result of a screenshot capture guarded by explicit native cursor hide/restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorCaptureOutcome<T> {
    pub value: T,
    pub restore_transport_lost: bool,
    /// False when restoring `set_agent_cursor_enabled(true)` failed or was not confirmed, so the
    /// engine must invalidate `cursor_synced` and re-enable the cursor on the next call.
    pub restore_ok: bool,
}

/// Error returned when a cursor-guarded capture fails (either during hide or during capture).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorCaptureError {
    pub error: AppError,
    pub transport_lost: bool,
    pub restore_ok: bool,
    /// True when the cursor hide/restore call failed with a dead-session code from [SESSION_DEAD_CODES].
    pub session_dead: bool,
}

/// Minimal port for dispatching cursor control tools to a driver (mocked in unit tests).
#[async_trait]
pub trait DriverCursorPort: Send + Sync {
    async fn call_cursor_tool(
        &self,
        tool: &str,
        args: Value,
        deadline: tokio::time::Instant,
    ) -> EnvelopeReply;
}

#[async_trait]
impl DriverCursorPort for CuaDriver {
    async fn call_cursor_tool(
        &self,
        tool: &str,
        args: Value,
        deadline: tokio::time::Instant,
    ) -> EnvelopeReply {
        self.call_envelope(tool, args, deadline).await
    }
}

/// True when a driver envelope settled cleanly with `isError != true`.
pub fn is_settled_ok(envelope: &Value) -> bool {
    envelope.get("status").and_then(Value::as_str) == Some("settled")
        && envelope
            .get("result")
            .and_then(Value::as_object)
            .is_some_and(|result| result.get("isError") != Some(&Value::Bool(true)))
}

/// Extracts the JSON object payload from `result.structuredContent`, falling back to a single
/// JSON object serialized in `result.content[*].text` only when `structuredContent` is absent.
fn extract_result_json_object(result: &serde_json::Map<String, Value>) -> Option<Value> {
    if let Some(structured) = result.get("structuredContent")
        && structured.is_object()
    {
        return Some(structured.clone());
    }
    let content = result.get("content").and_then(Value::as_array)?;
    let mut parsed: Option<Value> = None;
    for item in content {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        let Some(text) = obj.get("text").and_then(Value::as_str) else {
            continue;
        };
        let trimmed = text.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if !value.is_object() {
            continue;
        }
        if parsed.is_some() {
            // Multiple JSON objects in content is ambiguous: fail closed.
            return None;
        }
        parsed = Some(value);
    }
    parsed
}

/// True ONLY when the driver settled cleanly with an explicit refusal proving the native macOS
/// cursor overlay facility is absent in this driver process (`status == "settled"`,
/// `result.isError == true`, `status == "refused"`, `refusal.code == "facility_unavailable"`,
/// `refusal.facility == "macos_cursor_overlay"`).
///
/// Any timeout, transport loss, local `not_started` refusal, other facility, or generic error
/// returns `false` so screenshot capture fails closed.
pub fn is_cursor_overlay_facility_unavailable(envelope: &Value) -> bool {
    if envelope.get("status").and_then(Value::as_str) != Some("settled") {
        return false;
    }
    let Some(result) = envelope.get("result").and_then(Value::as_object) else {
        return false;
    };
    if result.get("isError") != Some(&Value::Bool(true)) {
        return false;
    }
    let Some(payload) = extract_result_json_object(result) else {
        return false;
    };
    if payload.get("status").and_then(Value::as_str) != Some("refused") {
        return false;
    }
    let Some(refusal) = payload.get("refusal").and_then(Value::as_object) else {
        return false;
    };
    refusal.get("code").and_then(Value::as_str) == Some("facility_unavailable")
        && refusal.get("facility").and_then(Value::as_str) == Some("macos_cursor_overlay")
}

/// Classifies the driver's response to `set_agent_cursor_enabled(false)`.
///
/// Returns:
/// - `Hidden` when the driver settled cleanly and positively confirmed `enabled: false` via
///   `SetAgentCursorEnabledOutput` (from `structuredContent` or a single JSON `content[*].text`).
/// - `OverlayUnavailable` when the driver settled with `facility_unavailable` for
///   `macos_cursor_overlay`, proving no native cursor overlay exists in this driver process.
/// - `Unconfirmed` on any timeout (`unknown_outcome`), refused start (`not_started`), other error
///   reply (`isError: true`), malformed payload, or `enabled: true` so capture fails closed.
pub fn classify_cursor_hide(envelope: &Value) -> CursorHideConfirmation {
    if is_settled_ok(envelope) {
        let Some(result) = envelope.get("result").and_then(Value::as_object) else {
            return CursorHideConfirmation::Unconfirmed;
        };
        let Some(payload) = extract_result_json_object(result) else {
            return CursorHideConfirmation::Unconfirmed;
        };
        return if serde_json::from_value::<SetAgentCursorEnabledOutput>(payload)
            .is_ok_and(|output| !output.enabled)
        {
            CursorHideConfirmation::Hidden
        } else {
            CursorHideConfirmation::Unconfirmed
        };
    }
    if is_cursor_overlay_facility_unavailable(envelope) {
        CursorHideConfirmation::OverlayUnavailable
    } else {
        CursorHideConfirmation::Unconfirmed
    }
}

/// True ONLY when the driver positively confirmed that no native agent cursor overlay is visible
/// (either `Hidden` or `OverlayUnavailable`).
pub fn is_cursor_hide_confirmed(envelope: &Value) -> bool {
    !matches!(
        classify_cursor_hide(envelope),
        CursorHideConfirmation::Unconfirmed
    )
}

/// Static fail-closed error returned whenever hiding the native cursor before a screenshot
/// cannot be confirmed.
pub fn cursor_hide_unconfirmed_error() -> AppError {
    AppError::new(
        "cursor_hide_unconfirmed",
        "Could not confirm the agent cursor is hidden before taking a screenshot; no picture was taken.",
        Effect::NotSent,
    )
    .with_next_step("Verify the computer use driver is responsive, then try capturing again.")
}

/// Initializes the host cursor session via `start_session` on driver startup so the theme, motion,
/// and badge policy are applied before the cursor is first rendered.
pub async fn start_driver_cursor_session(
    port: &dyn DriverCursorPort,
    config: &HostCursorConfig,
    deadline: tokio::time::Instant,
) -> CursorStartOutcome {
    start_driver_cursor_session_for(port, config, HOST_CURSOR_SESSION, deadline).await
}

/// Like [start_driver_cursor_session], scoped to an explicit session label (`goat-host-<gen>`).
pub async fn start_driver_cursor_session_for(
    port: &dyn DriverCursorPort,
    config: &HostCursorConfig,
    session: &str,
    deadline: tokio::time::Instant,
) -> CursorStartOutcome {
    let args = serde_json::to_value(start_session_input_for(config, session))
        .expect("StartSessionInput serializes to JSON");
    let reply = port
        .call_cursor_tool(StartSessionInput::TOOL_NAME, args, deadline)
        .await;
    let transport_lost = is_driver_connection_lost(&reply.envelope);
    CursorStartOutcome {
        ok: is_settled_ok(&reply.envelope),
        transport_lost,
    }
}

/// Applies the host-pinned cursor theme, motion policy, name badge mode, and enabled state to
/// the driver using typed `cua_driver_contract` payloads.
pub async fn sync_driver_cursor(
    port: &dyn DriverCursorPort,
    config: &HostCursorConfig,
    deadline: tokio::time::Instant,
) -> CursorSyncOutcome {
    sync_driver_cursor_for(port, config, HOST_CURSOR_SESSION, deadline).await
}

/// Like [sync_driver_cursor], scoped to an explicit session label (`goat-host-<generation>`).
pub async fn sync_driver_cursor_for(
    port: &dyn DriverCursorPort,
    config: &HostCursorConfig,
    session: &str,
    deadline: tokio::time::Instant,
) -> CursorSyncOutcome {
    let theme_args = serde_json::to_value(cursor_theme_input_for(config, session))
        .expect("SetAgentCursorThemeInput serializes to JSON");
    let theme = port
        .call_cursor_tool(SetAgentCursorThemeInput::TOOL_NAME, theme_args, deadline)
        .await;
    if is_driver_connection_lost(&theme.envelope) {
        return CursorSyncOutcome {
            theme_ok: false,
            motion_ok: false,
            badge_ok: false,
            enabled_ok: false,
            overlay_unavailable: false,
            transport_lost: true,
            session_dead: false,
        };
    }
    if is_session_dead_envelope(&theme.envelope) {
        return CursorSyncOutcome {
            theme_ok: false,
            motion_ok: false,
            badge_ok: false,
            enabled_ok: false,
            overlay_unavailable: false,
            transport_lost: false,
            session_dead: true,
        };
    }
    if is_cursor_overlay_facility_unavailable(&theme.envelope) {
        return CursorSyncOutcome {
            theme_ok: false,
            motion_ok: false,
            badge_ok: false,
            enabled_ok: false,
            overlay_unavailable: true,
            transport_lost: false,
            session_dead: false,
        };
    }

    let motion_args = serde_json::to_value(cursor_motion_input_for(config, session))
        .expect("SetAgentCursorMotionInput serializes to JSON");
    let motion = port
        .call_cursor_tool(SetAgentCursorMotionInput::TOOL_NAME, motion_args, deadline)
        .await;
    if is_driver_connection_lost(&motion.envelope) {
        return CursorSyncOutcome {
            theme_ok: is_settled_ok(&theme.envelope),
            motion_ok: false,
            badge_ok: false,
            enabled_ok: false,
            overlay_unavailable: false,
            transport_lost: true,
            session_dead: false,
        };
    }
    if is_session_dead_envelope(&motion.envelope) {
        return CursorSyncOutcome {
            theme_ok: is_settled_ok(&theme.envelope),
            motion_ok: false,
            badge_ok: false,
            enabled_ok: false,
            overlay_unavailable: false,
            transport_lost: false,
            session_dead: true,
        };
    }
    if is_cursor_overlay_facility_unavailable(&motion.envelope) {
        return CursorSyncOutcome {
            theme_ok: is_settled_ok(&theme.envelope),
            motion_ok: false,
            badge_ok: false,
            enabled_ok: false,
            overlay_unavailable: true,
            transport_lost: false,
            session_dead: false,
        };
    }

    let badge_args = serde_json::to_value(cursor_badge_input_for(config, session))
        .expect("SetAgentCursorBadgeInput serializes to JSON");
    let badge = port
        .call_cursor_tool(SetAgentCursorBadgeInput::TOOL_NAME, badge_args, deadline)
        .await;
    if is_driver_connection_lost(&badge.envelope) {
        return CursorSyncOutcome {
            theme_ok: is_settled_ok(&theme.envelope),
            motion_ok: is_settled_ok(&motion.envelope),
            badge_ok: false,
            enabled_ok: false,
            overlay_unavailable: false,
            transport_lost: true,
            session_dead: false,
        };
    }
    if is_session_dead_envelope(&badge.envelope) {
        return CursorSyncOutcome {
            theme_ok: is_settled_ok(&theme.envelope),
            motion_ok: is_settled_ok(&motion.envelope),
            badge_ok: false,
            enabled_ok: false,
            overlay_unavailable: false,
            transport_lost: false,
            session_dead: true,
        };
    }
    if is_cursor_overlay_facility_unavailable(&badge.envelope) {
        return CursorSyncOutcome {
            theme_ok: is_settled_ok(&theme.envelope),
            motion_ok: is_settled_ok(&motion.envelope),
            badge_ok: false,
            enabled_ok: false,
            overlay_unavailable: true,
            transport_lost: false,
            session_dead: false,
        };
    }

    let enabled_args = serde_json::to_value(cursor_enabled_input_for(
        config.effective_enabled(),
        session,
    ))
    .expect("SetAgentCursorEnabledInput serializes to JSON");
    let enabled = port
        .call_cursor_tool(
            SetAgentCursorEnabledInput::TOOL_NAME,
            enabled_args,
            deadline,
        )
        .await;
    let transport_lost = is_driver_connection_lost(&enabled.envelope);
    let session_dead = is_session_dead_envelope(&enabled.envelope);
    CursorSyncOutcome {
        theme_ok: is_settled_ok(&theme.envelope),
        motion_ok: is_settled_ok(&motion.envelope),
        badge_ok: is_settled_ok(&badge.envelope),
        enabled_ok: is_settled_ok(&enabled.envelope),
        overlay_unavailable: is_cursor_overlay_facility_unavailable(&enabled.envelope),
        transport_lost,
        session_dead,
    }
}

/// Explicitly hides the native agent cursor and verifies confirmation from the driver.
/// Fails closed if the hide call fails, times out, or returns an unconfirmed state.
pub async fn confirm_cursor_hidden(
    port: &dyn DriverCursorPort,
    deadline: tokio::time::Instant,
) -> Result<CursorHideConfirmation, CursorCaptureError> {
    confirm_cursor_hidden_for(port, HOST_CURSOR_SESSION, deadline).await
}

/// Like [confirm_cursor_hidden], scoped to an explicit session label (`goat-host-<generation>`).
pub async fn confirm_cursor_hidden_for(
    port: &dyn DriverCursorPort,
    session: &str,
    deadline: tokio::time::Instant,
) -> Result<CursorHideConfirmation, CursorCaptureError> {
    let args = serde_json::to_value(cursor_enabled_input_for(false, session))
        .expect("SetAgentCursorEnabledInput serializes to JSON");
    let reply = port
        .call_cursor_tool(SetAgentCursorEnabledInput::TOOL_NAME, args, deadline)
        .await;
    match classify_cursor_hide(&reply.envelope) {
        state @ (CursorHideConfirmation::Hidden | CursorHideConfirmation::OverlayUnavailable) => {
            Ok(state)
        }
        CursorHideConfirmation::Unconfirmed => {
            let transport_lost = is_driver_connection_lost(&reply.envelope);
            let session_dead = is_session_dead_envelope(&reply.envelope);
            let status = reply
                .envelope
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("missing");
            let is_error = reply
                .envelope
                .get("result")
                .and_then(|r| r.get("isError"))
                .and_then(Value::as_bool);
            let payload = reply
                .envelope
                .get("result")
                .and_then(Value::as_object)
                .and_then(extract_result_json_object);
            let refusal = payload.as_ref().and_then(|s| s.get("refusal"));
            let refusal_code = refusal.and_then(|r| r.get("code")).and_then(Value::as_str);
            let refusal_facility = refusal
                .and_then(|r| r.get("facility"))
                .and_then(Value::as_str);
            tracing::warn!(
                target: "goat2_host::cua::cursor_sync",
                transport_lost,
                session_dead,
                status,
                ?is_error,
                ?refusal_code,
                ?refusal_facility,
                "refusing screenshot capture: native agent cursor hide was not confirmed"
            );
            Err(CursorCaptureError {
                error: cursor_hide_unconfirmed_error(),
                transport_lost,
                restore_ok: true,
                session_dead,
            })
        }
    }
}

/// Result of restoring the native driver cursor (`set_agent_cursor_enabled(true)`) after a
/// screenshot capture has cleared privacy, redaction, and safety gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorRestoreOutcome {
    pub restore_ok: bool,
    pub transport_lost: bool,
    pub session_dead: bool,
}

/// Restores the native driver cursor (`set_agent_cursor_enabled(true)`) for `session`, bounded
/// strictly to [`CURSOR_RESTORE_TIMEOUT`].
pub async fn restore_driver_cursor_for(
    port: &dyn DriverCursorPort,
    session: &str,
) -> CursorRestoreOutcome {
    let restore_deadline = tokio::time::Instant::now() + CURSOR_RESTORE_TIMEOUT;
    let args = serde_json::to_value(cursor_enabled_input_for(true, session))
        .expect("SetAgentCursorEnabledInput serializes to JSON");
    let restored = port
        .call_cursor_tool(
            SetAgentCursorEnabledInput::TOOL_NAME,
            args,
            restore_deadline,
        )
        .await;
    let transport_lost = is_driver_connection_lost(&restored.envelope);
    let session_dead = is_session_dead_envelope(&restored.envelope);
    let restore_ok = is_settled_ok(&restored.envelope);
    if !restore_ok {
        tracing::warn!(
            target: "goat2_host::cua::cursor_sync",
            transport_lost,
            session_dead,
            "failed to restore native agent cursor after screenshot capture"
        );
    }
    CursorRestoreOutcome {
        restore_ok,
        transport_lost,
        session_dead,
    }
}

/// Runs `capture_fn` ONLY after the driver confirms no native agent cursor is visible.
/// If `restore_enabled` is true and a native cursor overlay was actually hidden (not unavailable),
/// restores `set_agent_cursor_enabled(true)` after `capture_fn` completes (whether capture
/// succeeded or failed), strictly bounded to `CURSOR_RESTORE_TIMEOUT`.
pub async fn capture_with_hidden_cursor<T, F, Fut>(
    port: &dyn DriverCursorPort,
    restore_enabled: bool,
    deadline: tokio::time::Instant,
    capture_fn: F,
) -> Result<CursorCaptureOutcome<T>, CursorCaptureError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, AppError>>,
{
    capture_with_hidden_cursor_for(
        port,
        HOST_CURSOR_SESSION,
        restore_enabled,
        deadline,
        capture_fn,
    )
    .await
}

/// Like [capture_with_hidden_cursor], scoped to an explicit session label (`goat-host-<gen>`).
pub async fn capture_with_hidden_cursor_for<T, F, Fut>(
    port: &dyn DriverCursorPort,
    session: &str,
    restore_enabled: bool,
    deadline: tokio::time::Instant,
    capture_fn: F,
) -> Result<CursorCaptureOutcome<T>, CursorCaptureError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, AppError>>,
{
    let hide_state = confirm_cursor_hidden_for(port, session, deadline).await?;
    let outcome = capture_fn().await;
    let restored = if restore_enabled && hide_state == CursorHideConfirmation::Hidden {
        restore_driver_cursor_for(port, session).await
    } else {
        CursorRestoreOutcome {
            restore_ok: true,
            transport_lost: false,
            session_dead: false,
        }
    };
    match outcome {
        Ok(value) => Ok(CursorCaptureOutcome {
            value,
            restore_transport_lost: restored.transport_lost,
            restore_ok: restored.restore_ok,
        }),
        Err(error) => Err(CursorCaptureError {
            error,
            transport_lost: restored.transport_lost,
            restore_ok: restored.restore_ok,
            session_dead: restored.session_dead,
        }),
    }
}

#[cfg(test)]
mod tests;
