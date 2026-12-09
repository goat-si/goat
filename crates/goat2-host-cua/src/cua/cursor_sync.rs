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

use std::collections::{HashMap, VecDeque};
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
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::driver::{CuaDriver, EnvelopeReply, is_driver_connection_lost};
use crate::screen::app_port::{AppError, Effect};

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

/// Maximum number of distinct host-driven cursor keys tracked in one [HostCursorEmitter].
const MAX_HOST_CURSOR_KEYS: usize = 64;

/// One monotonic host-driven cursor frame streamed over `host_cursor_frame` on daemon-backed
/// transports (Windows, Linux, and unpackaged macOS embedded daemons).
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
}

impl HostCursorFrame {
    /// True when the key is non-empty and both coordinates are finite numbers.
    pub fn is_valid(&self) -> bool {
        !self.key.trim().is_empty() && self.x.is_finite() && self.y.is_finite()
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

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;

    use super::*;

    struct FakeCursorPort {
        calls: Mutex<Vec<(String, Value, tokio::time::Instant)>>,
        replies: Mutex<VecDeque<Value>>,
    }

    impl FakeCursorPort {
        fn new(replies: Vec<Value>) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                replies: Mutex::new(replies.into()),
            }
        }

        fn recorded(&self) -> Vec<(String, Value)> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(tool, args, _)| (tool.clone(), args.clone()))
                .collect()
        }

        fn recorded_deadlines(&self) -> Vec<(String, tokio::time::Instant)> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(tool, _, deadline)| (tool.clone(), *deadline))
                .collect()
        }
    }

    #[async_trait]
    impl DriverCursorPort for FakeCursorPort {
        async fn call_cursor_tool(
            &self,
            tool: &str,
            args: Value,
            deadline: tokio::time::Instant,
        ) -> EnvelopeReply {
            self.calls
                .lock()
                .unwrap()
                .push((tool.to_owned(), args, deadline));
            let envelope = self.replies.lock().unwrap().pop_front().unwrap_or_else(|| {
                json!({
                    "status": "settled",
                    "result": {
                        "isError": false,
                        "structuredContent": {}
                    }
                })
            });
            EnvelopeReply {
                envelope,
                images: Vec::new(),
            }
        }
    }

    fn settled(structured: Value) -> Value {
        json!({
            "status": "settled",
            "result": {
                "isError": false,
                "structuredContent": structured
            }
        })
    }

    #[tokio::test]
    async fn capture_proceeds_only_after_hide_confirmed_and_restores_when_enabled() {
        let port = FakeCursorPort::new(vec![
            settled(json!({"session": HOST_CURSOR_SESSION, "enabled": false})),
            settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
        ]);
        let captured = AtomicUsize::new(0);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        let result = capture_with_hidden_cursor(&port, true, deadline, || async {
            captured.fetch_add(1, Ordering::SeqCst);
            Ok("frame-ok")
        })
        .await
        .unwrap();

        assert_eq!(result.value, "frame-ok");
        assert!(!result.restore_transport_lost);
        assert_eq!(captured.load(Ordering::SeqCst), 1);
        assert_eq!(
            port.recorded(),
            vec![
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({"session": HOST_CURSOR_SESSION, "enabled": false})
                ),
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({"session": HOST_CURSOR_SESSION, "enabled": true})
                ),
            ]
        );
    }

    #[tokio::test]
    async fn capture_does_not_reenable_cursor_when_disabled_in_settings() {
        let port = FakeCursorPort::new(vec![settled(
            json!({"session": HOST_CURSOR_SESSION, "enabled": false}),
        )]);
        let captured = AtomicUsize::new(0);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        let result = capture_with_hidden_cursor(&port, false, deadline, || async {
            captured.fetch_add(1, Ordering::SeqCst);
            Ok("frame-ok")
        })
        .await
        .unwrap();

        assert_eq!(result.value, "frame-ok");
        assert_eq!(captured.load(Ordering::SeqCst), 1);
        assert_eq!(
            port.recorded(),
            vec![(
                "set_agent_cursor_enabled".to_owned(),
                json!({"session": HOST_CURSOR_SESSION, "enabled": false})
            )]
        );
    }

    #[tokio::test]
    async fn capture_fails_closed_when_hide_errors_times_out_or_is_unconfirmed() {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let cases = [
            // Driver returned an error.
            (
                json!({
                    "status": "settled",
                    "result": {
                        "isError": true,
                        "structuredContent": {"code": "overlay_error"}
                    }
                }),
                false,
            ),
            // Driver timed out without transport loss.
            (
                json!({
                    "status": "unknown_outcome",
                    "error": {"code": -32000, "message": "no answer before deadline", "transportLost": false}
                }),
                false,
            ),
            // Driver crashed / closed transport.
            (
                json!({
                    "status": "unknown_outcome",
                    "error": {"code": -32000, "message": "transport closed", "transportLost": true}
                }),
                true,
            ),
            // Tool refused before starting.
            (
                json!({
                    "status": "not_started",
                    "result": {"isError": true}
                }),
                false,
            ),
            // Driver settled but still reports enabled: true.
            (
                settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
                false,
            ),
            // Driver settled without confirming enabled state.
            (settled(json!({"session": HOST_CURSOR_SESSION})), false),
            // Driver settled without required session field on SetAgentCursorEnabledOutput.
            (settled(json!({"enabled": false})), false),
            // facility_unavailable for a DIFFERENT facility must still fail closed.
            (
                json!({
                    "status": "settled",
                    "result": {
                        "isError": true,
                        "structuredContent": {
                            "status": "refused",
                            "refusal": {
                                "code": "facility_unavailable",
                                "facility": "screen_capture"
                            }
                        }
                    }
                }),
                false,
            ),
            // facility_unavailable without facility field must fail closed.
            (
                json!({
                    "status": "settled",
                    "result": {
                        "isError": true,
                        "structuredContent": {
                            "status": "refused",
                            "refusal": {"code": "facility_unavailable"}
                        }
                    }
                }),
                false,
            ),
            // facility_unavailable with status != "refused" must fail closed.
            (
                json!({
                    "status": "settled",
                    "result": {
                        "isError": true,
                        "structuredContent": {
                            "status": "error",
                            "refusal": {
                                "code": "facility_unavailable",
                                "facility": "macos_cursor_overlay"
                            }
                        }
                    }
                }),
                false,
            ),
            // Local not_started refusal must fail closed even if payload mentions macos_cursor_overlay.
            (
                json!({
                    "status": "not_started",
                    "result": {
                        "isError": true,
                        "structuredContent": {
                            "status": "refused",
                            "refusal": {
                                "code": "facility_unavailable",
                                "facility": "macos_cursor_overlay"
                            }
                        }
                    }
                }),
                false,
            ),
            // Freeform text content without structured JSON must fail closed.
            (
                json!({
                    "status": "settled",
                    "result": {
                        "isError": false,
                        "content": [{"type": "text", "text": "Agent cursor disabled."}]
                    }
                }),
                false,
            ),
            // Text JSON content confirming enabled: true must fail closed.
            (
                json!({
                    "status": "settled",
                    "result": {
                        "isError": false,
                        "content": [{"type": "text", "text": "{\"session\":\"goat-host\",\"enabled\":true}"}]
                    }
                }),
                false,
            ),
            // Text JSON content with unrelated {ok: true} must fail closed.
            (
                json!({
                    "status": "settled",
                    "result": {
                        "isError": false,
                        "content": [{"type": "text", "text": "{\"ok\":true}"}]
                    }
                }),
                false,
            ),
        ];

        for (reply, expect_lost) in cases {
            let port = FakeCursorPort::new(vec![reply.clone()]);
            let captured = AtomicUsize::new(0);
            let err = capture_with_hidden_cursor(&port, true, deadline, || async {
                captured.fetch_add(1, Ordering::SeqCst);
                Ok("must-not-capture")
            })
            .await
            .unwrap_err();
            assert_eq!(err.error.code(), "cursor_hide_unconfirmed", "{reply}");
            assert_eq!(err.error.effect(), Effect::NotSent, "{reply}");
            assert_eq!(err.transport_lost, expect_lost, "{reply}");
            assert_eq!(
                captured.load(Ordering::SeqCst),
                0,
                "screenshot must never run when hide is unconfirmed: {reply}"
            );
            assert_eq!(
                port.recorded().len(),
                1,
                "restore must not run after failed hide: {reply}"
            );
        }
    }

    #[tokio::test]
    async fn cursor_restore_deadline_is_strictly_bounded_to_restore_timeout() {
        let port = FakeCursorPort::new(vec![
            settled(json!({"session": HOST_CURSOR_SESSION, "enabled": false})),
            settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
        ]);
        let long_capture_deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        let before = tokio::time::Instant::now();

        let _ = capture_with_hidden_cursor(&port, true, long_capture_deadline, || async {
            Ok("frame-ok")
        })
        .await
        .unwrap();

        let after = tokio::time::Instant::now();
        let deadlines = port.recorded_deadlines();
        assert_eq!(deadlines.len(), 2);
        assert_eq!(deadlines[0].0, "set_agent_cursor_enabled");
        assert_eq!(deadlines[1].0, "set_agent_cursor_enabled");
        let restore_deadline = deadlines[1].1;
        assert!(
            restore_deadline <= after + CURSOR_RESTORE_TIMEOUT + Duration::from_millis(50),
            "restore deadline must be strictly bounded to CURSOR_RESTORE_TIMEOUT"
        );
        assert!(
            restore_deadline < long_capture_deadline - Duration::from_secs(50),
            "restore deadline must never inherit a long capture deadline"
        );
        assert!(restore_deadline >= before + CURSOR_RESTORE_TIMEOUT - Duration::from_millis(50));
    }

    #[tokio::test]
    async fn cursor_restores_even_when_capture_returns_error() {
        let port = FakeCursorPort::new(vec![
            settled(json!({"session": HOST_CURSOR_SESSION, "enabled": false})),
            settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
        ]);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        let err = capture_with_hidden_cursor(&port, true, deadline, || async {
            Err::<(), AppError>(AppError::new(
                "downstream_failure",
                "capture failed",
                Effect::NotSent,
            ))
        })
        .await
        .unwrap_err();

        assert_eq!(err.error.code(), "downstream_failure");
        assert_eq!(
            port.recorded(),
            vec![
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({"session": HOST_CURSOR_SESSION, "enabled": false})
                ),
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({"session": HOST_CURSOR_SESSION, "enabled": true})
                ),
            ]
        );
    }

    #[tokio::test]
    async fn sync_pins_host_theme_and_motion_and_respects_badge_and_enabled_settings() {
        let port = FakeCursorPort::new(vec![
            settled(json!({"session": HOST_CURSOR_SESSION, "theme": {"id": "goat.default"}})),
            settled(
                json!({"session": HOST_CURSOR_SESSION, "motion": {"style": "signature_arc", "timing": "steady"}}),
            ),
            settled(
                json!({"session": HOST_CURSOR_SESSION, "badge": {"show_session_label": false}}),
            ),
            settled(json!({"session": HOST_CURSOR_SESSION, "enabled": true})),
        ]);
        let mut config = HostCursorConfig::default();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        let out = sync_driver_cursor(&port, &config, deadline).await;
        assert!(out.all_ok());
        assert_eq!(
            port.recorded(),
            vec![
                (
                    "set_agent_cursor_theme".to_owned(),
                    json!({
                        "session": HOST_CURSOR_SESSION,
                        "theme_id": "goat.default",
                        "reduced_motion": "auto"
                    })
                ),
                (
                    "set_agent_cursor_motion".to_owned(),
                    json!({
                        "session": HOST_CURSOR_SESSION,
                        "style": "signature_arc",
                        "timing": "steady"
                    })
                ),
                (
                    "set_agent_cursor_badge".to_owned(),
                    json!({
                        "session": HOST_CURSOR_SESSION,
                        "show_session_label": false
                    })
                ),
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({
                        "session": HOST_CURSOR_SESSION,
                        "enabled": true
                    })
                ),
            ]
        );

        // Minimal mode shows the badge when 2+ bots are active or waiting for user.
        assert!(!config.show_session_label());
        config.active_bots = 2;
        assert!(config.show_session_label());
        config.active_bots = 1;
        config.waiting_for_user = true;
        assert!(config.show_session_label());
        config.waiting_for_user = false;
        assert!(!config.show_session_label());

        // Always mode shows the badge even for a single active bot.
        config.cursor_name_label = CursorNameLabel::Always;
        assert!(config.show_session_label());

        // Host show_agent_cursor=false overrides agent_cursor_enabled=true.
        config.show_agent_cursor = false;
        config.agent_cursor_enabled = true;
        assert!(!config.effective_enabled());
    }

    #[test]
    fn typed_cursor_payloads_and_fixture_outputs_validate_against_driver_contracts() {
        let config = HostCursorConfig::default();
        let start_val = serde_json::to_value(start_session_input(&config)).unwrap();
        let theme_val = serde_json::to_value(cursor_theme_input(&config)).unwrap();
        let motion_val = serde_json::to_value(cursor_motion_input(&config)).unwrap();
        let badge_val = serde_json::to_value(cursor_badge_input(&config)).unwrap();
        let enabled_val = serde_json::to_value(cursor_enabled_input(false)).unwrap();

        // Round-trip every payload through the strict `deny_unknown_fields` contract inputs.
        assert_eq!(
            serde_json::from_value::<StartSessionInput>(start_val.clone()).unwrap(),
            start_session_input(&config)
        );
        assert_eq!(
            serde_json::from_value::<SetAgentCursorThemeInput>(theme_val.clone()).unwrap(),
            cursor_theme_input(&config)
        );
        assert_eq!(
            serde_json::from_value::<SetAgentCursorMotionInput>(motion_val.clone()).unwrap(),
            cursor_motion_input(&config)
        );
        assert_eq!(
            serde_json::from_value::<SetAgentCursorBadgeInput>(badge_val.clone()).unwrap(),
            cursor_badge_input(&config)
        );
        assert_eq!(
            serde_json::from_value::<SetAgentCursorEnabledInput>(enabled_val.clone()).unwrap(),
            cursor_enabled_input(false)
        );

        // Validate every tool payload against `cua_driver_contract::tool_contract` required fields
        // and allowed input field sets.
        let inputs = [
            (StartSessionInput::TOOL_NAME, start_val),
            (SetAgentCursorThemeInput::TOOL_NAME, theme_val),
            (SetAgentCursorMotionInput::TOOL_NAME, motion_val),
            (SetAgentCursorBadgeInput::TOOL_NAME, badge_val),
            (SetAgentCursorEnabledInput::TOOL_NAME, enabled_val),
        ];
        for (tool_name, payload) in inputs {
            let contract = cua_driver_contract::tool_contract(tool_name)
                .unwrap_or_else(|| panic!("missing contract for {tool_name}"));
            let allowed_fields = cua_driver_contract::tool_input_fields(tool_name)
                .unwrap_or_else(|| panic!("missing input fields for {tool_name}"));
            let obj = payload.as_object().expect("object payload");
            for key in obj.keys() {
                assert!(
                    allowed_fields.contains(key),
                    "{tool_name} sent unknown field {key}"
                );
            }
            if let Some(required) = contract
                .input_schema
                .get("required")
                .and_then(Value::as_array)
            {
                for req in required {
                    let req_key = req.as_str().expect("string required key");
                    assert!(
                        obj.contains_key(req_key),
                        "{tool_name} missing required field {req_key} in {payload}"
                    );
                }
            }
        }

        // Validate canonical success outputs for all cursor tools against the driver contract.
        let outputs = [
            (
                "set_agent_cursor_enabled",
                json!({"session": HOST_CURSOR_SESSION, "enabled": false}),
            ),
            (
                "set_agent_cursor_badge",
                json!({
                    "session": HOST_CURSOR_SESSION,
                    "badge": {"show_session_label": false}
                }),
            ),
            (
                "set_agent_cursor_theme",
                json!({
                    "session": HOST_CURSOR_SESSION,
                    "theme": {
                        "id": HOST_CURSOR_THEME_ID,
                        "version": "1",
                        "profile": "default",
                        "reduced_motion": "auto",
                        "fallback": null
                    }
                }),
            ),
            (
                "set_agent_cursor_motion",
                json!({
                    "session": HOST_CURSOR_SESSION,
                    "motion": {
                        "style": "signature_arc",
                        "timing": "steady",
                        "start_handle": 0.3,
                        "end_handle": 0.3,
                        "arc_size": 0.25,
                        "arc_flow": 0.0,
                        "spring": 0.72,
                        "glide_duration_ms": 0.0,
                        "dwell_after_click_ms": 80.0,
                        "idle_hide_ms": 15000.0,
                        "turn_radius": 80.0
                    }
                }),
            ),
        ];
        for (tool_name, output) in outputs {
            let valid = cua_driver_contract::validate_success_output(tool_name, output.clone())
                .unwrap_or_else(|err| panic!("{tool_name} output rejected: {err}"));
            assert!(valid, "{tool_name} output must validate");
        }
        assert!(is_cursor_hide_confirmed(&settled(json!({
            "session": HOST_CURSOR_SESSION,
            "enabled": false
        }))));
    }

    #[test]
    fn with_cursor_session_injects_host_session_only_when_absent_on_objects() {
        assert_eq!(
            with_cursor_session(json!({"x": 10, "y": 20})),
            json!({"x": 10, "y": 20, "session": HOST_CURSOR_SESSION})
        );
        assert_eq!(
            with_cursor_session(json!({"x": 10, "session": "custom"})),
            json!({"x": 10, "session": "custom"})
        );
        assert_eq!(with_cursor_session(json!(null)), json!(null));
        assert_eq!(with_cursor_session(json!([1, 2])), json!([1, 2]));
    }

    #[tokio::test]
    async fn capture_proceeds_without_restore_when_macos_cursor_overlay_facility_unavailable() {
        let refusal = json!({
            "status": "settled",
            "result": {
                "content": [{
                    "type": "text",
                    "text": "macOS agent cursor overlay is unavailable: this runtime owner has no certified AppKit main-thread host adapter"
                }],
                "isError": true,
                "structuredContent": {
                    "status": "refused",
                    "refusal": {
                        "code": "facility_unavailable",
                        "facility": "macos_cursor_overlay",
                        "message": "macOS agent cursor overlay is unavailable"
                    },
                    "safety": {
                        "possibleCommit": false,
                        "retryClass": "none",
                        "writeStatus": "refused",
                        "code": "facility_unavailable"
                    }
                }
            }
        });
        let port = FakeCursorPort::new(vec![refusal]);
        let captured = AtomicUsize::new(0);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        let result = capture_with_hidden_cursor(&port, true, deadline, || async {
            captured.fetch_add(1, Ordering::SeqCst);
            Ok("frame-ok")
        })
        .await
        .expect("macos_cursor_overlay facility_unavailable proves no native cursor exists");

        assert_eq!(result.value, "frame-ok");
        assert!(result.restore_ok);
        assert!(!result.restore_transport_lost);
        assert_eq!(captured.load(Ordering::SeqCst), 1);
        assert_eq!(
            port.recorded(),
            vec![(
                "set_agent_cursor_enabled".to_owned(),
                json!({"session": HOST_CURSOR_SESSION, "enabled": false})
            )],
            "must skip redundant restore when overlay facility is unavailable"
        );
    }

    #[test]
    fn classify_cursor_hide_supports_content_text_json_and_mark_unverified_safety_field() {
        let with_safety = settled(json!({
            "session": HOST_CURSOR_SESSION,
            "enabled": false,
            "safety": {"possibleCommit": false, "writeStatus": "settled"}
        }));
        assert_eq!(
            classify_cursor_hide(&with_safety),
            CursorHideConfirmation::Hidden
        );
        assert!(is_cursor_hide_confirmed(&with_safety));

        let content_json_hidden = json!({
            "status": "settled",
            "result": {
                "isError": false,
                "content": [{
                    "type": "text",
                    "text": "{\"session\":\"goat-host\",\"enabled\":false}"
                }]
            }
        });
        assert_eq!(
            classify_cursor_hide(&content_json_hidden),
            CursorHideConfirmation::Hidden
        );

        let content_json_unavail = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "content": [{
                    "type": "text",
                    "text": "{\"status\":\"refused\",\"refusal\":{\"code\":\"facility_unavailable\",\"facility\":\"macos_cursor_overlay\"}}"
                }]
            }
        });
        assert_eq!(
            classify_cursor_hide(&content_json_unavail),
            CursorHideConfirmation::OverlayUnavailable
        );
    }

    #[tokio::test]
    async fn sync_driver_cursor_short_circuits_on_macos_cursor_overlay_unavailable() {
        let refusal = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "status": "refused",
                    "refusal": {
                        "code": "facility_unavailable",
                        "facility": "macos_cursor_overlay"
                    }
                }
            }
        });
        let port = FakeCursorPort::new(vec![refusal]);
        let config = HostCursorConfig::default();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        let out = sync_driver_cursor(&port, &config, deadline).await;
        assert!(out.overlay_unavailable);
        assert!(!out.transport_lost);
        assert!(out.settled_for_cache());
        assert_eq!(
            port.recorded().len(),
            1,
            "must short-circuit after theme refusal instead of sending 3 redundant failing RPCs"
        );
    }

    struct FakeHostCursorTransport {
        outcomes: Mutex<VecDeque<FrameOutcome>>,
        sent_frames: Mutex<Vec<HostCursorFrame>>,
        forgotten: Mutex<Vec<String>>,
    }

    impl FakeHostCursorTransport {
        fn new(outcomes: Vec<FrameOutcome>) -> Self {
            Self {
                outcomes: Mutex::new(outcomes.into()),
                sent_frames: Mutex::new(Vec::new()),
                forgotten: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl HostCursorTransport for FakeHostCursorTransport {
        async fn send_cursor_frame(&self, frame: &HostCursorFrame) -> FrameOutcome {
            self.sent_frames.lock().unwrap().push(frame.clone());
            self.outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(FrameOutcome::Applied)
        }

        async fn send_cursor_forget(&self, key: &str) -> bool {
            self.forgotten.lock().unwrap().push(key.to_owned());
            true
        }
    }

    #[tokio::test]
    async fn host_cursor_emitter_enforces_monotonic_generations_reconnect_epoch_and_non_finite_rejection()
     {
        let transport = FakeHostCursorTransport::new(vec![
            FrameOutcome::Applied,
            FrameOutcome::NotDelivered,
            FrameOutcome::Applied,
            FrameOutcome::Applied,
        ]);
        let mut emitter = HostCursorEmitter::new();
        assert_eq!(emitter.epoch(), 1);

        // Non-finite coordinates and empty keys are rejected without touching transport.
        for (k, x, y) in [
            ("t1:win:7", f64::NAN, 10.0),
            ("t1:win:7", 10.0, f64::INFINITY),
            ("t1:win:7", f64::NEG_INFINITY, 10.0),
            ("", 10.0, 20.0),
            ("   ", 10.0, 20.0),
        ] {
            assert!(
                emit_host_cursor_frame(&transport, &mut emitter, k, x, y, true, false)
                    .await
                    .is_none(),
                "invalid frame ({k:?}, {x}, {y}) must be rejected"
            );
        }
        assert!(transport.sent_frames.lock().unwrap().is_empty());

        // First valid frame -> (epoch 1, gen 1) applied -> acked advances.
        let (f1, o1) = emit_host_cursor_frame(
            &transport,
            &mut emitter,
            "t1:win:7",
            100.0,
            200.0,
            true,
            false,
        )
        .await
        .unwrap();
        assert_eq!((f1.epoch, f1.generation, o1), (1, 1, FrameOutcome::Applied));
        assert_eq!(emitter.acked_generation("t1:win:7"), Some((1, 1)));

        // Second frame returns NotDelivered -> acked generation MUST NOT advance.
        let (f2, o2) = emit_host_cursor_frame(
            &transport,
            &mut emitter,
            "t1:win:7",
            120.0,
            220.0,
            true,
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            (f2.epoch, f2.generation, o2),
            (1, 2, FrameOutcome::NotDelivered)
        );
        assert_eq!(
            emitter.acked_generation("t1:win:7"),
            Some((1, 1)),
            "NotDelivered must never advance acked generation"
        );

        // Third frame succeeds -> (epoch 1, gen 3) applied -> acked advances to (1, 3).
        let (f3, o3) = emit_host_cursor_frame(
            &transport,
            &mut emitter,
            "t1:win:7",
            120.0,
            220.0,
            true,
            true,
        )
        .await
        .unwrap();
        assert_eq!((f3.epoch, f3.generation, o3), (1, 3, FrameOutcome::Applied));
        assert_eq!(emitter.acked_generation("t1:win:7"), Some((1, 3)));

        // Reconnect bumps epoch to 2 and restarts per-key generation at 1.
        assert_eq!(emitter.on_reconnect(), 2);
        assert_eq!(emitter.acked_generation("t1:win:7"), None);
        let (f4, o4) = emit_host_cursor_frame(
            &transport,
            &mut emitter,
            "t1:win:7",
            150.0,
            250.0,
            true,
            false,
        )
        .await
        .unwrap();
        assert_eq!((f4.epoch, f4.generation, o4), (2, 1, FrameOutcome::Applied));
        assert_eq!(emitter.acked_generation("t1:win:7"), Some((2, 1)));

        // Forget clears local tracking and emits host_cursor_forget.
        assert!(forget_host_cursor(&transport, &mut emitter, "t1:win:7").await);
        assert_eq!(emitter.acked_generation("t1:win:7"), None);
        assert_eq!(
            *transport.forgotten.lock().unwrap(),
            vec!["t1:win:7".to_owned()]
        );
    }

    #[test]
    fn df704_session_dead_codes_and_generation_scoped_session_labels() {
        assert_eq!(host_cursor_session_for_generation(0), "goat-host");
        assert_eq!(host_cursor_session_for_generation(1), "goat-host-1");
        assert_eq!(host_cursor_session_for_generation(42), "goat-host-42");

        for dead in [
            "session_ended",
            "session_not_started",
            "session_unavailable",
            "SESSION_ENDED",
        ] {
            assert!(
                is_session_dead_code(dead),
                "{dead} must be dead-session code"
            );
            let env = json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "status": "refused",
                        "refusal": {"code": dead}
                    }
                }
            });
            assert!(is_session_dead_envelope(&env), "{dead} envelope must match");
        }

        // Step 3: protocol errors and security revocations must NEVER be classified as dead sessions.
        for excluded in [
            "session_required",
            "transport_lease_required",
            "session_revoked",
            "pointer_busy",
        ] {
            assert!(
                !is_session_dead_code(excluded),
                "{excluded} must be excluded from SESSION_DEAD_CODES"
            );
            let env = json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {
                        "status": "refused",
                        "refusal": {"code": excluded}
                    }
                }
            });
            assert!(
                !is_session_dead_envelope(&env),
                "{excluded} envelope must NOT match is_session_dead_envelope"
            );
        }

        // Non-error settled envelope must never match even if payload mentions code.
        let ok_env = settled(json!({"code": "session_ended"}));
        assert!(!is_session_dead_envelope(&ok_env));
    }
}
