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

/// Host-owned driver cursor session label passed on `start_session` and all cursor tool calls.
pub const HOST_CURSOR_SESSION: &str = "goat-host";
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
    StartSessionInput {
        session: Some(HOST_CURSOR_SESSION.to_owned()),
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
    SetAgentCursorThemeInput {
        session: HOST_CURSOR_SESSION.to_owned(),
        theme_id: config.theme_id().to_owned(),
        reduced_motion: CursorReducedMotion::Auto,
    }
}

/// Builds the typed `set_agent_cursor_motion` input for the host cursor session.
pub fn cursor_motion_input(_config: &HostCursorConfig) -> SetAgentCursorMotionInput {
    SetAgentCursorMotionInput {
        session: HOST_CURSOR_SESSION.to_owned(),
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
    SetAgentCursorBadgeInput {
        session: HOST_CURSOR_SESSION.to_owned(),
        show_session_label: config.show_session_label(),
    }
}

/// Builds the typed `set_agent_cursor_enabled` input for the host cursor session.
pub fn cursor_enabled_input(enabled: bool) -> SetAgentCursorEnabledInput {
    SetAgentCursorEnabledInput {
        session: HOST_CURSOR_SESSION.to_owned(),
        enabled,
    }
}

/// Ensures a forwarded driver tool argument object carries `"session": HOST_CURSOR_SESSION`
/// when `"session"` is absent, so input, launch, observe, and cursor control calls all operate
/// on the same host cursor session. Non-object values are returned untouched.
pub fn with_cursor_session(mut args: Value) -> Value {
    if let Some(map) = args.as_object_mut() {
        map.entry("session")
            .or_insert_with(|| Value::String(HOST_CURSOR_SESSION.to_owned()));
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
    pub transport_lost: bool,
}

impl CursorSyncOutcome {
    pub fn all_ok(self) -> bool {
        self.theme_ok && self.motion_ok && self.badge_ok && self.enabled_ok && !self.transport_lost
    }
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

/// True ONLY when the driver positively confirmed that the agent cursor overlay is disabled,
/// verified by deserializing `structuredContent` into `SetAgentCursorEnabledOutput`.
///
/// Any timeout (`unknown_outcome`), refused start (`not_started`), error reply (`isError: true`),
/// malformed `structuredContent`, or `enabled: true` returns `false` so capture fails closed.
pub fn is_cursor_hide_confirmed(envelope: &Value) -> bool {
    if !is_settled_ok(envelope) {
        return false;
    }
    let Some(structured) = envelope
        .get("result")
        .and_then(|r| r.get("structuredContent"))
    else {
        return false;
    };
    serde_json::from_value::<SetAgentCursorEnabledOutput>(structured.clone())
        .is_ok_and(|output| !output.enabled)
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
    let args = serde_json::to_value(start_session_input(config))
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
    let theme_args = serde_json::to_value(cursor_theme_input(config))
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
            transport_lost: true,
        };
    }

    let motion_args = serde_json::to_value(cursor_motion_input(config))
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
            transport_lost: true,
        };
    }

    let badge_args = serde_json::to_value(cursor_badge_input(config))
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
            transport_lost: true,
        };
    }

    let enabled_args = serde_json::to_value(cursor_enabled_input(config.effective_enabled()))
        .expect("SetAgentCursorEnabledInput serializes to JSON");
    let enabled = port
        .call_cursor_tool(
            SetAgentCursorEnabledInput::TOOL_NAME,
            enabled_args,
            deadline,
        )
        .await;
    let transport_lost = is_driver_connection_lost(&enabled.envelope);
    CursorSyncOutcome {
        theme_ok: is_settled_ok(&theme.envelope),
        motion_ok: is_settled_ok(&motion.envelope),
        badge_ok: is_settled_ok(&badge.envelope),
        enabled_ok: is_settled_ok(&enabled.envelope),
        transport_lost,
    }
}

/// Explicitly hides the native agent cursor and verifies confirmation from the driver.
/// Fails closed if the hide call fails, times out, or returns an unconfirmed state.
pub async fn confirm_cursor_hidden(
    port: &dyn DriverCursorPort,
    deadline: tokio::time::Instant,
) -> Result<(), CursorCaptureError> {
    let args = serde_json::to_value(cursor_enabled_input(false))
        .expect("SetAgentCursorEnabledInput serializes to JSON");
    let reply = port
        .call_cursor_tool(SetAgentCursorEnabledInput::TOOL_NAME, args, deadline)
        .await;
    if is_cursor_hide_confirmed(&reply.envelope) {
        Ok(())
    } else {
        let transport_lost = is_driver_connection_lost(&reply.envelope);
        tracing::warn!(
            target: "goat2_host::cua::cursor_sync",
            transport_lost,
            "refusing screenshot capture: native agent cursor hide was not confirmed"
        );
        Err(CursorCaptureError {
            error: cursor_hide_unconfirmed_error(),
            transport_lost,
            restore_ok: true,
        })
    }
}

/// Runs `capture_fn` ONLY after the driver confirms the native agent cursor is hidden.
/// If `restore_enabled` is true, restores `set_agent_cursor_enabled(true)` after `capture_fn`
/// completes (whether capture succeeded or failed), strictly bounded to `CURSOR_RESTORE_TIMEOUT`.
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
    confirm_cursor_hidden(port, deadline).await?;
    let outcome = capture_fn().await;
    let mut restore_transport_lost = false;
    let mut restore_ok = true;
    if restore_enabled {
        let restore_deadline = tokio::time::Instant::now() + CURSOR_RESTORE_TIMEOUT;
        let args = serde_json::to_value(cursor_enabled_input(true))
            .expect("SetAgentCursorEnabledInput serializes to JSON");
        let restored = port
            .call_cursor_tool(
                SetAgentCursorEnabledInput::TOOL_NAME,
                args,
                restore_deadline,
            )
            .await;
        restore_transport_lost = is_driver_connection_lost(&restored.envelope);
        if !is_settled_ok(&restored.envelope) {
            restore_ok = false;
            tracing::warn!(
                target: "goat2_host::cua::cursor_sync",
                transport_lost = restore_transport_lost,
                "failed to restore native agent cursor after screenshot capture"
            );
        }
    }
    match outcome {
        Ok(value) => Ok(CursorCaptureOutcome {
            value,
            restore_transport_lost,
            restore_ok,
        }),
        Err(error) => Err(CursorCaptureError {
            error,
            transport_lost: restore_transport_lost,
            restore_ok,
        }),
    }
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
}
