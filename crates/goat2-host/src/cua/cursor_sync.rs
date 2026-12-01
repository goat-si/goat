//! Host-owned native agent cursor synchronization and fail-closed screenshot hide protocol.
//!
//! The host pins the native cursor theme (`goat.default`) and motion policy
//! (`signature_arc` + `steady` timing) whenever a computer-use driver starts or host settings
//! change. Agents may only request showing or hiding the cursor within the host's
//! `showAgentCursor` setting; they cannot override theme or motion.
//!
//! Before every screenshot capture, the host explicitly hides the native agent cursor via
//! `set_agent_cursor_enabled(false)` and verifies positive confirmation (`status == "settled"`,
//! `isError != true`, `structuredContent.enabled == false`). If hiding fails, times out, or
//! returns an unconfirmed response, capture fails closed so a screenshot is never taken with an
//! unconfirmed visible agent cursor.

use std::future::Future;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{CursorNameLabel, HostSettings};
use serde_json::{Value, json};

use super::driver::{CuaDriver, EnvelopeReply};
use crate::screen::app_port::{AppError, Effect};

/// Host-pinned native cursor theme identifier. Agents cannot override this theme.
pub const HOST_CURSOR_THEME_ID: &str = "goat.default";
/// Host-pinned native cursor trajectory style. Agents cannot override motion style.
pub const HOST_CURSOR_MOTION_STYLE: &str = "signature_arc";
/// Host-pinned native cursor timing curve. Agents cannot override motion timing.
pub const HOST_CURSOR_MOTION_TIMING: &str = "steady";
/// Host-pinned reduced-motion policy (`auto` follows the operating system setting).
pub const HOST_CURSOR_REDUCED_MOTION: &str = "auto";
/// Bounded grace period for restoring the cursor overlay after a screenshot finishes.
const CURSOR_RESTORE_TIMEOUT: Duration = Duration::from_secs(2);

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

/// Result of pushing host cursor settings to the native driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorSyncOutcome {
    pub theme_ok: bool,
    pub motion_ok: bool,
    pub badge_ok: bool,
    pub enabled_ok: bool,
}

impl CursorSyncOutcome {
    pub fn all_ok(self) -> bool {
        self.theme_ok && self.motion_ok && self.badge_ok && self.enabled_ok
    }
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

/// True ONLY when the driver positively confirmed that the agent cursor overlay is disabled.
///
/// Any timeout (`unknown_outcome`), refused start (`not_started`), error reply (`isError: true`),
/// missing `structuredContent.enabled`, or `enabled: true` returns `false` so capture fails
/// closed.
pub fn is_cursor_hide_confirmed(envelope: &Value) -> bool {
    if !is_settled_ok(envelope) {
        return false;
    }
    envelope
        .get("result")
        .and_then(|r| r.get("structuredContent"))
        .and_then(|sc| sc.get("enabled"))
        == Some(&Value::Bool(false))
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

/// Applies the host-pinned cursor theme, motion policy, name badge mode, and enabled state to
/// the driver.
pub async fn sync_driver_cursor(
    port: &dyn DriverCursorPort,
    config: &HostCursorConfig,
    deadline: tokio::time::Instant,
) -> CursorSyncOutcome {
    let theme = port
        .call_cursor_tool(
            "set_agent_cursor_theme",
            json!({
                "theme_id": config.theme_id(),
                "reduced_motion": HOST_CURSOR_REDUCED_MOTION,
            }),
            deadline,
        )
        .await;
    let motion = port
        .call_cursor_tool(
            "set_agent_cursor_motion",
            json!({
                "style": config.motion_style(),
                "timing": config.motion_timing(),
            }),
            deadline,
        )
        .await;
    let badge = port
        .call_cursor_tool(
            "set_agent_cursor_badge",
            json!({
                "show_session_label": config.show_session_label(),
            }),
            deadline,
        )
        .await;
    let enabled = port
        .call_cursor_tool(
            "set_agent_cursor_enabled",
            json!({
                "enabled": config.effective_enabled(),
            }),
            deadline,
        )
        .await;
    CursorSyncOutcome {
        theme_ok: is_settled_ok(&theme.envelope),
        motion_ok: is_settled_ok(&motion.envelope),
        badge_ok: is_settled_ok(&badge.envelope),
        enabled_ok: is_settled_ok(&enabled.envelope),
    }
}

/// Explicitly hides the native agent cursor and verifies confirmation from the driver.
/// Fails closed if the hide call fails, times out, or returns an unconfirmed state.
pub async fn confirm_cursor_hidden(
    port: &dyn DriverCursorPort,
    deadline: tokio::time::Instant,
) -> Result<(), AppError> {
    let reply = port
        .call_cursor_tool(
            "set_agent_cursor_enabled",
            json!({ "enabled": false }),
            deadline,
        )
        .await;
    if is_cursor_hide_confirmed(&reply.envelope) {
        Ok(())
    } else {
        tracing::warn!(
            target: "goat2_host::cua::cursor_sync",
            "refusing screenshot capture: native agent cursor hide was not confirmed"
        );
        Err(cursor_hide_unconfirmed_error())
    }
}

/// Runs `capture_fn` ONLY after the driver confirms the native agent cursor is hidden.
/// If `restore_enabled` is true, restores `set_agent_cursor_enabled(true)` after `capture_fn`
/// completes (whether capture succeeded or failed).
pub async fn capture_with_hidden_cursor<T, F, Fut>(
    port: &dyn DriverCursorPort,
    restore_enabled: bool,
    deadline: tokio::time::Instant,
    capture_fn: F,
) -> Result<T, AppError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, AppError>>,
{
    confirm_cursor_hidden(port, deadline).await?;
    let outcome = capture_fn().await;
    if restore_enabled {
        let restore_deadline = (tokio::time::Instant::now() + CURSOR_RESTORE_TIMEOUT).max(deadline);
        let restored = port
            .call_cursor_tool(
                "set_agent_cursor_enabled",
                json!({ "enabled": true }),
                restore_deadline,
            )
            .await;
        if !is_settled_ok(&restored.envelope) {
            tracing::warn!(
                target: "goat2_host::cua::cursor_sync",
                "failed to restore native agent cursor after screenshot capture"
            );
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct FakeCursorPort {
        calls: Mutex<Vec<(String, Value)>>,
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
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl DriverCursorPort for FakeCursorPort {
        async fn call_cursor_tool(
            &self,
            tool: &str,
            args: Value,
            _deadline: tokio::time::Instant,
        ) -> EnvelopeReply {
            self.calls.lock().unwrap().push((tool.to_owned(), args));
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
            settled(json!({"session": "default", "enabled": false})),
            settled(json!({"session": "default", "enabled": true})),
        ]);
        let captured = AtomicUsize::new(0);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        let result = capture_with_hidden_cursor(&port, true, deadline, || async {
            captured.fetch_add(1, Ordering::SeqCst);
            Ok("frame-ok")
        })
        .await;

        assert_eq!(result.unwrap(), "frame-ok");
        assert_eq!(captured.load(Ordering::SeqCst), 1);
        assert_eq!(
            port.recorded(),
            vec![
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({"enabled": false})
                ),
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({"enabled": true})
                ),
            ]
        );
    }

    #[tokio::test]
    async fn capture_does_not_reenable_cursor_when_disabled_in_settings() {
        let port = FakeCursorPort::new(vec![settled(
            json!({"session": "default", "enabled": false}),
        )]);
        let captured = AtomicUsize::new(0);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

        let result = capture_with_hidden_cursor(&port, false, deadline, || async {
            captured.fetch_add(1, Ordering::SeqCst);
            Ok("frame-ok")
        })
        .await;

        assert_eq!(result.unwrap(), "frame-ok");
        assert_eq!(captured.load(Ordering::SeqCst), 1);
        assert_eq!(
            port.recorded(),
            vec![(
                "set_agent_cursor_enabled".to_owned(),
                json!({"enabled": false})
            )]
        );
    }

    #[tokio::test]
    async fn capture_fails_closed_when_hide_errors_times_out_or_is_unconfirmed() {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let cases = [
            // Driver returned an error.
            json!({
                "status": "settled",
                "result": {
                    "isError": true,
                    "structuredContent": {"code": "overlay_error"}
                }
            }),
            // Driver timed out / transport dropped.
            json!({
                "status": "unknown_outcome",
                "error": {"code": -32000, "message": "no answer before deadline"}
            }),
            // Tool refused before starting.
            json!({
                "status": "not_started",
                "result": {"isError": true}
            }),
            // Driver settled but still reports enabled: true.
            settled(json!({"session": "default", "enabled": true})),
            // Driver settled without confirming enabled state.
            settled(json!({"session": "default"})),
        ];

        for reply in cases {
            let port = FakeCursorPort::new(vec![reply.clone()]);
            let captured = AtomicUsize::new(0);
            let err = capture_with_hidden_cursor(&port, true, deadline, || async {
                captured.fetch_add(1, Ordering::SeqCst);
                Ok("must-not-capture")
            })
            .await
            .unwrap_err();
            assert_eq!(err.code(), "cursor_hide_unconfirmed", "{reply}");
            assert_eq!(err.effect(), Effect::NotSent, "{reply}");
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
    async fn cursor_restores_even_when_capture_returns_error() {
        let port = FakeCursorPort::new(vec![
            settled(json!({"session": "default", "enabled": false})),
            settled(json!({"session": "default", "enabled": true})),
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

        assert_eq!(err.code(), "downstream_failure");
        assert_eq!(
            port.recorded(),
            vec![
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({"enabled": false})
                ),
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({"enabled": true})
                ),
            ]
        );
    }

    #[tokio::test]
    async fn sync_pins_host_theme_and_motion_and_respects_badge_and_enabled_settings() {
        let port = FakeCursorPort::new(vec![
            settled(json!({"theme": {"id": "goat.default"}})),
            settled(json!({"motion": {"style": "signature_arc", "timing": "steady"}})),
            settled(json!({"badge": {"show_session_label": false}})),
            settled(json!({"enabled": true})),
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
                    json!({"theme_id": "goat.default", "reduced_motion": "auto"})
                ),
                (
                    "set_agent_cursor_motion".to_owned(),
                    json!({"style": "signature_arc", "timing": "steady"})
                ),
                (
                    "set_agent_cursor_badge".to_owned(),
                    json!({"show_session_label": false})
                ),
                (
                    "set_agent_cursor_enabled".to_owned(),
                    json!({"enabled": true})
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
}
