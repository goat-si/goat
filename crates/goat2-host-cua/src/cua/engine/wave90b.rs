//! The driver owns live stack probes, AX PID teardown and surrogate-safe chunking. The host
//! checks the target, evaluates supplied stacks and redacts refusals.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::*;
use crate::cua::desktop::window_stack::{
    DRIVER_WINDOW_STACK_SAFETY_MIN_VERSION, DesktopTargetSafetyOutcome, LiveWindowStackProbe,
    WindowStackProbeResult, WindowStackTarget, check_desktop_target_safe,
    check_target_baseline_safe, driver_supports_window_stack_safety,
    resolve_screen_points_for_input,
};
#[cfg(target_os = "macos")]
use crate::cua::pid_ownership::inspect_live_pid;

impl CuaAppEngine {
    /// Replaces the live window-stack safety probe (used by deterministic integration tests).
    pub fn set_window_stack_probe(&self, probe: Arc<dyn LiveWindowStackProbe>) {
        *self
            .window_stack_probe
            .write()
            .unwrap_or_else(|e| e.into_inner()) = probe;
    }

    /// Only a read proves that a browser window is not private. Raising the window puts nothing into it.
    #[allow(
        clippy::result_large_err,
        reason = "AppError is the crate-wide computer-use error type"
    )]
    pub(super) fn refuse_unread_browser(
        driver: Option<&CuaDriver>,
        bound: &BoundWindow,
        tool: &str,
    ) -> Result<(), AppError> {
        if !is_private_mode_enabled_from_env()
            || tool == "bring_to_front"
            || !crate::cua::desktop::browser_identity::is_browser(bound)
            // Without a window there is nothing to read. invoke_menu proved that right before.
            || (tool == "invoke_menu" && bound.window_id == 0)
            || driver.is_some_and(|driver| driver.read_as_ordinary(bound.pid, bound.window_id))
        {
            return Ok(());
        }
        Err(not_sent(
            "stale_reference",
            "GOAT has not read this browser window, so it may be private; nothing was sent.",
            "Call app.observe(), then send the input again. A private window stays refused.",
        ))
    }

    /// A menu command on a handle without a window goes to whichever window the app has in front. So a browser must
    /// have none right now.
    pub(super) async fn refuse_menu_over_browser_windows(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        key: &(ThreadId, String),
    ) -> Result<(), AppError> {
        let (Some(bound), Some(driver)) = (inner.bound.get(key), inner.driver.as_ref()) else {
            return Ok(());
        };
        if bound.window_id != 0
            || !is_private_mode_enabled_from_env()
            || !crate::cua::desktop::browser_identity::is_browser(bound)
        {
            return Ok(());
        }
        let pid = bound.pid;
        let reply = driver
            .call_envelope("list_windows", json!({"pid": pid}), ctx.deadline)
            .await;
        let stopped = self.dispatch_embedded_daemon_signals(inner, &reply.envelope);
        Self::record_driver_call_outcome(inner, &reply.envelope);
        if stopped {
            return Err(Self::emergency_stopped_error());
        }
        let list = driver_value(&reply.envelope);
        let complete =
            list.and_then(|list| list.get("enumeration_complete")) != Some(&json!(false));
        // A window on another Space or a minimized one counts too: the menu can act on it.
        let windowless = complete
            && crate::cua::desktop::windows::parse_window_list(list, pid, None).is_some_and(
                |windows| {
                    !windows.iter().any(|window| {
                        crate::cua::desktop::windows::app_window_layer(
                            window.layer,
                            window.width,
                            window.height,
                        ) && window.width.unwrap_or(2.0) > 1.0
                            && window.height.unwrap_or(2.0) > 1.0
                    })
                },
            );
        if windowless {
            return Ok(());
        }
        Err(not_sent(
            "stale_reference",
            "This browser handle has no window, but the browser may have one by now; nothing was sent.",
            "Call screen.discover(), bind the window with its windowId and observe it.",
        ))
    }

    /// Runs fail-closed window-stack safety verification (`check_desktop_target_safe`) before
    /// dispatching desktop input. Never leaks peer or excluded window titles, bundle IDs, or
    /// foreign PIDs in errors or logs.
    #[allow(
        clippy::result_large_err,
        reason = "engine methods return AppError directly for consistency across CuaAppEngine"
    )]
    pub(super) fn check_live_window_stack_locked(
        &self,
        inner: &Inner,
        key: &(ThreadId, String),
        tool: &str,
        forwarded: &Value,
        window_point: Option<(f64, f64)>,
    ) -> Result<(), AppError> {
        let Some(bound) = inner.bound.get(key) else {
            return Ok(());
        };
        Self::refuse_unread_browser(inner.driver.as_ref(), bound, tool)?;
        let Ok(pid32) = u32::try_from(bound.pid) else {
            return Err(not_sent(
                "window_stack_unverified",
                "Target process ID is out of range; nothing was sent.",
                "Bind the window again before acting.",
            ));
        };
        let target_pid_alive = {
            #[cfg(target_os = "macos")]
            {
                inspect_live_pid(pid32).is_some()
            }
            #[cfg(not(target_os = "macos"))]
            {
                true
            }
        };
        let target = WindowStackTarget {
            pid: pid32,
            window_id: bound.window_id,
            bundle_id: bound
                .bundle_id
                .clone()
                .or_else(|| Some(bound.app_id.clone())),
            private_mode_enabled: is_private_mode_enabled_from_env(),
            secure_input_active: self.is_secure_input_active(),
            helper_verifies_private_titles: false,
            overlay_pid: inner
                .driver
                .as_ref()
                .and_then(|d| d.helper())
                .map(|h| h.pid),
            target_pid_alive,
        };
        let probe = self
            .window_stack_probe
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let outcome = match probe.snapshot() {
            WindowStackProbeResult::Live(live_windows) => {
                let empty = Map::new();
                let fwd_map = forwarded.as_object().unwrap_or(&empty);
                let screenshot_pixels = bound
                    .latest_screenshot
                    .as_ref()
                    .filter(|s| s.pixel_width > 0.0 && s.pixel_height > 0.0)
                    .map(|s| (s.pixel_width, s.pixel_height));
                let (delivery_mode, points) = resolve_screen_points_for_input(
                    tool,
                    fwd_map,
                    window_point,
                    bound.window_bounds.or(bound.frames_basis),
                    screenshot_pixels,
                );
                check_desktop_target_safe(&target, delivery_mode, &live_windows, &points, &[])
            }
            WindowStackProbeResult::PlatformDriverOwned => {
                let driver_version = inner.driver.as_ref().map(CuaDriver::version).unwrap_or("");
                if !driver_supports_window_stack_safety(driver_version) {
                    let token = SafeRefusalCode::parse_or_unknown("window_stack_unverifiable");
                    tracing::warn!(
                        target: "goat2_host::cua::window_stack",
                        driver_version,
                        min_version = DRIVER_WINDOW_STACK_SAFETY_MIN_VERSION,
                        "refused desktop input: driver version predates driver-owned window-stack safety"
                    );
                    return Err(AppError::new(
                        "driver_outdated",
                        "Desktop window-stack safety requires a newer computer use driver; nothing was sent.",
                        Effect::NotSent,
                    )
                        .with_next_step(
                            "Update the computer use driver to the pinned release before sending desktop input.",
                        )
                        .with_raw_code(token.clone())
                        .with_detail(token),
                    );
                }
                check_target_baseline_safe(&target)
            }
            WindowStackProbeResult::ProbeFailed => {
                return Err(not_sent(
                    "window_stack_unverified",
                    "Live window stack probe failed; desktop input was refused before dispatch.",
                    "Verify Desktop access and observe the window again before retrying.",
                ));
            }
            #[cfg(test)]
            WindowStackProbeResult::TestPassthrough => check_target_baseline_safe(&target),
        };
        match outcome {
            DesktopTargetSafetyOutcome::Safe => Ok(()),
            DesktopTargetSafetyOutcome::Unsafe(refusal) => {
                tracing::warn!(
                    target: "goat2_host::cua::window_stack",
                    code = refusal.code,
                    detail = refusal.detail,
                    occluder_excluded_or_private = refusal
                        .redacted_occluder
                        .as_ref()
                        .map(|o| o.is_excluded_or_private),
                    occluder_layer = refusal.redacted_occluder.as_ref().map(|o| o.layer),
                    "refused desktop input on live window-stack safety gate"
                );
                let token = SafeRefusalCode::parse_or_unknown(refusal.detail);
                Err(
                    AppError::new(refusal.code, refusal.message, Effect::NotSent)
                        .with_next_step(refusal.next_step)
                        .with_raw_code(token.clone())
                        .with_detail(token),
                )
            }
        }
    }
}
