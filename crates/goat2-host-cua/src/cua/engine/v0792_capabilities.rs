//! Host-gated `v0.79.2-goat.1` capability entry points on [CuaAppEngine].
//!
//! Enforces the full CUA safety gate set (`plan_mode`, `enabled`, `emergency_stop`,
//! `session_lock`, `secure_input_active`, `remote_proxy_guard`, `live_control_state`, `pause`,
//! `unconfirmed_stop_fence`, `--read-only`, denylist, and secret-free audit logging) both before
//! and after acquiring `self.inner.lock()`, and bounds every driver call by `ctx.deadline`.

use cua_driver_contract::notifications::{
    DismissNotificationInput, DismissNotificationOutput, ListNotificationsInput,
    ListNotificationsOutput, NotificationActionInput, NotificationActionOutput,
    WaitNotificationInput, WaitNotificationOutput,
};
use cua_driver_contract::rich_paste::{RichPasteOutcome, RichPasteRequest};

use super::*;
use crate::cua::capabilities::{
    DriverCapabilities, MAX_HOST_WAIT_NOTIFICATION_MS, ScrollCalibration,
    clamp_wait_notification_input,
};
use crate::cua::driver::CuaError;

fn map_v0792_cua_error(err: CuaError) -> AppError {
    match err {
        CuaError::NotAllowed { .. } => not_sent(
            "unsupported",
            "This v0.79.2 driver capability is not available or not allowed by manifest policy.",
            "Ensure the pinned driver supports and permits this capability before retrying.",
        ),
        CuaError::Invalid { .. } => not_sent(
            "invalid_argument",
            "The capability request failed validation; nothing was sent.",
            "Fix the request fields and retry.",
        ),
        CuaError::Tool {
            code: Some(code), ..
        } if code == cua_driver_contract::COMPUTER_DENYLIST_REFUSED_CODE => not_sent(
            "app_excluded",
            "Target application is excluded from desktop automation by security policy.",
            "Target only approved, non-excluded applications.",
        )
        .with_raw_code(SafeRefusalCode::parse_or_unknown(
            cua_driver_contract::COMPUTER_DENYLIST_REFUSED_CODE,
        )),
        CuaError::Tool {
            code: Some(code), ..
        } if code == cua_driver_contract::rich_paste::RICH_PASTE_TOO_LARGE_CODE => not_sent(
            "text_limit",
            "Rich paste payload exceeds the 1 MiB safety limit; nothing was sent.",
            "Reduce the rich paste payload below 1 MiB and retry.",
        )
        .with_raw_code(SafeRefusalCode::parse_or_unknown(
            cua_driver_contract::rich_paste::RICH_PASTE_TOO_LARGE_CODE,
        )),
        CuaError::Tool { code, .. } => {
            let mut app_err = not_sent(
                "driver_refused",
                "The computer use driver refused the request; nothing was sent.",
                "Inspect the driver state and retry if appropriate.",
            );
            if let Some(raw) = code {
                app_err = app_err.with_raw_code(SafeRefusalCode::parse_or_unknown(&raw));
            }
            app_err
        }
        CuaError::Unverifiable { .. } => AppError::new(
            "unknown_outcome",
            "No usable answer came back from the driver; the action may have happened.",
            Effect::Unknown,
        )
        .with_next_step("Observe the desktop state before retrying."),
        CuaError::Start(_) | CuaError::Version { .. } | CuaError::Protocol { .. } => not_sent(
            "downstream_failure",
            "The computer use driver failed to satisfy the v0.79.2 contract.",
            "Check driver readiness and retry.",
        ),
    }
}

fn non_empty_target(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|v| !v.is_empty())
}

impl CuaAppEngine {
    /// Checks all synchronous host safety gates (used both pre-lock and post-lock to prevent
    /// TOCTOU races if Esc/lock/secure-input/pause/takeover/read-only changes while waiting on
    /// `self.inner.lock()`).
    #[allow(
        clippy::result_large_err,
        reason = "engine methods return AppError directly for consistency across CuaAppEngine"
    )]
    fn enforce_v0792_sync_gates(
        &self,
        ctx: &AppCallCtx,
        mutating: bool,
        target_apps: &[Option<&str>],
    ) -> Result<(), AppError> {
        if !self.is_enabled() {
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.is_session_locked() {
            return Err(Self::screen_locked_error());
        }
        if self.is_secure_input_active() {
            return Err(secure_refusal());
        }
        if goat2_contracts::is_remote_app_thread(&ctx.thread) {
            return Err(not_sent(
                "remote_admin_tool_blocked",
                "Clipboard and desktop notification capabilities cannot be invoked remotely.",
                "Perform this step locally on the host.",
            ));
        }
        let mut checked_any_app = false;
        for candidate in target_apps {
            if let Some(app) = non_empty_target(*candidate) {
                checked_any_app = true;
                if self.live_control_state.is_thread_pid_or_app_controlled(
                    &ctx.thread,
                    None,
                    Some(app),
                ) {
                    return Err(not_sent(
                        "user_in_control",
                        "The person is currently controlling this app from live view.",
                        "Wait until the person gives back control, then continue.",
                    ));
                }
            }
        }
        if !checked_any_app
            && self
                .live_control_state
                .is_thread_pid_or_app_controlled(&ctx.thread, None, None)
        {
            return Err(not_sent(
                "user_in_control",
                "The person is currently controlling this app from live view.",
                "Wait until the person gives back control, then continue.",
            ));
        }
        if self.pause().is_paused() {
            return Err(not_sent(
                "screen_paused",
                "Computer use is paused because the person used the screen.",
                "Wait until computer use resumes, then retry.",
            ));
        }
        if mutating && self.mcp_flags().read_only {
            return Err(not_sent(
                "read_only_mode",
                "Mutating desktop capabilities are refused while --read-only mode is active.",
                "Disable --read-only mode before invoking mutating capabilities.",
            ));
        }
        Ok(())
    }

    #[allow(
        clippy::result_large_err,
        reason = "engine methods return AppError directly for consistency across CuaAppEngine"
    )]
    async fn enforce_v0792_host_gates(
        &self,
        ctx: &AppCallCtx,
        mutating: bool,
        target_apps: &[Option<&str>],
    ) -> Result<(), AppError> {
        if self.desk.plan_mode(&ctx.thread).await {
            return Err(not_sent(
                "plan_mode_read_only",
                "Computer use is refused while this thread is in Plan mode (read-only).",
                "Switch out of Plan mode before using desktop capabilities.",
            ));
        }
        self.enforce_v0792_sync_gates(ctx, mutating, target_apps)
    }

    #[allow(
        clippy::result_large_err,
        reason = "engine methods return AppError directly for consistency across CuaAppEngine"
    )]
    fn active_driver_for_v0792<'a>(&self, inner: &'a Inner) -> Result<&'a CuaDriver, AppError> {
        if inner.unconfirmed_stop_fence {
            return Err(Self::driver_stop_unconfirmed_error());
        }
        let Some(driver) = inner.driver.as_ref() else {
            return Err(Self::driver_unavailable_error());
        };
        if driver.is_connection_lost() {
            return Err(Self::driver_unavailable_error());
        }
        Ok(driver)
    }

    fn audit_v0792_record(
        &self,
        ctx: &AppCallCtx,
        method: AppMethod,
        effect: Option<Effect>,
        ok: bool,
    ) {
        let record = crate::cua::audit_log::Record::new(ctx, method, effect, ok, None);
        let _ = self.desk.audit(&record);
    }

    /// Probes the active driver's negotiated `v0.79.2-goat.1` capabilities.
    /// Returns all-`false` fail-closed when Computer Use is disabled, stopped, locked, fenced, or
    /// no driver is running.
    pub async fn active_driver_capabilities(&self) -> DriverCapabilities {
        if !self.is_enabled() || self.is_emergency_stopped() || self.is_session_locked() {
            return DriverCapabilities::default();
        }
        let inner = self.inner.lock().await;
        if !self.is_enabled()
            || self.is_emergency_stopped()
            || self.is_session_locked()
            || inner.unconfirmed_stop_fence
        {
            return DriverCapabilities::default();
        }
        let Some(driver) = inner.driver.as_ref() else {
            return DriverCapabilities::default();
        };
        if driver.is_connection_lost() {
            return DriverCapabilities::default();
        }
        driver.probe_capabilities().await
    }

    /// Resolves calibrated scroll parameters against the active driver's negotiated capabilities.
    pub async fn resolve_scroll_calibration(
        &self,
        by: cua_driver_contract::ScrollBy,
        amount: u64,
    ) -> ScrollCalibration {
        let caps = self.active_driver_capabilities().await;
        ScrollCalibration::resolve(&caps, by, amount)
    }

    /// Host-gated rich clipboard write (`clipboard_write_rich`), never echoing payload contents.
    pub async fn clipboard_write_rich(
        &self,
        ctx: &AppCallCtx,
        req: &RichPasteRequest,
        session: Option<&str>,
    ) -> Result<RichPasteOutcome, AppError> {
        self.enforce_v0792_host_gates(ctx, true, &[]).await?;
        self.audit_v0792_record(ctx, AppMethod::TypeText, None, false);
        let Ok(inner) = tokio::time::timeout_at(ctx.deadline, self.inner.lock()).await else {
            return Err(not_sent(
                "timeout",
                "Another app call held computer use until this call's time ran out.",
                "Retry when computer use is idle.",
            ));
        };
        self.enforce_v0792_sync_gates(ctx, true, &[])?;
        let driver = self.active_driver_for_v0792(&inner)?;
        let res = match tokio::time::timeout_at(
            ctx.deadline,
            driver.clipboard_write_rich(req, session),
        )
        .await
        {
            Ok(inner_res) => inner_res.map_err(map_v0792_cua_error),
            Err(_) => Err(AppError::new(
                "unknown_outcome",
                "Rich paste timed out before the driver answered; the clipboard may have changed.",
                Effect::Unknown,
            )
            .with_next_step("Observe the desktop state before retrying.")),
        };
        let effect = match &res {
            Ok(_) => Effect::Started,
            Err(e) => e.effect(),
        };
        self.audit_v0792_record(ctx, AppMethod::TypeText, Some(effect), res.is_ok());
        res
    }

    /// Host-gated desktop notification listing (`list_notifications`).
    pub async fn list_notifications(
        &self,
        ctx: &AppCallCtx,
        input: &ListNotificationsInput,
    ) -> Result<ListNotificationsOutput, AppError> {
        let targets = [input.app_id.as_deref()];
        self.enforce_v0792_host_gates(ctx, false, &targets).await?;
        self.audit_v0792_record(ctx, AppMethod::ListWindows, None, false);
        let Ok(inner) = tokio::time::timeout_at(ctx.deadline, self.inner.lock()).await else {
            return Err(not_sent(
                "timeout",
                "Another app call held computer use until this call's time ran out.",
                "Retry when computer use is idle.",
            ));
        };
        self.enforce_v0792_sync_gates(ctx, false, &targets)?;
        let driver = self.active_driver_for_v0792(&inner)?;
        let res =
            match tokio::time::timeout_at(ctx.deadline, driver.list_notifications(input)).await {
                Ok(inner_res) => inner_res.map_err(map_v0792_cua_error),
                Err(_) => Err(not_sent(
                    "timeout",
                    "Listing desktop notifications timed out.",
                    "Retry listing notifications.",
                )),
            };
        let effect = match &res {
            Ok(_) => Effect::NotSent,
            Err(e) => e.effect(),
        };
        self.audit_v0792_record(ctx, AppMethod::ListWindows, Some(effect), res.is_ok());
        res
    }

    /// Host-gated desktop notification wait (`wait_notification`) with strict post-lock timeout
    /// clamping to remaining deadline and [`MAX_HOST_WAIT_NOTIFICATION_MS`].
    pub async fn wait_notification(
        &self,
        ctx: &AppCallCtx,
        input: &WaitNotificationInput,
    ) -> Result<WaitNotificationOutput, AppError> {
        let targets = [input.app_id.as_deref()];
        self.enforce_v0792_host_gates(ctx, false, &targets).await?;
        self.audit_v0792_record(ctx, AppMethod::WaitFor, None, false);
        let Ok(inner) = tokio::time::timeout_at(ctx.deadline, self.inner.lock()).await else {
            return Err(not_sent(
                "timeout",
                "Another app call held computer use until this call's time ran out.",
                "Retry when computer use is idle.",
            ));
        };
        self.enforce_v0792_sync_gates(ctx, false, &targets)?;
        let driver = self.active_driver_for_v0792(&inner)?;
        let remaining_ms = ctx
            .deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .as_millis()
            .min(u128::from(MAX_HOST_WAIT_NOTIFICATION_MS)) as u64;
        let bounded = clamp_wait_notification_input(input, remaining_ms);
        let res =
            match tokio::time::timeout_at(ctx.deadline, driver.wait_notification(&bounded)).await {
                Ok(inner_res) => inner_res.map_err(map_v0792_cua_error),
                Err(_) => Err(not_sent(
                    "timeout",
                    "Waiting for a desktop notification timed out.",
                    "List notifications or retry with a shorter wait.",
                )),
            };
        let effect = match &res {
            Ok(_) => Effect::NotSent,
            Err(e) => e.effect(),
        };
        self.audit_v0792_record(ctx, AppMethod::WaitFor, Some(effect), res.is_ok());
        res
    }

    /// Host-gated desktop notification action (`notification_action`).
    pub async fn notification_action(
        &self,
        ctx: &AppCallCtx,
        input: &NotificationActionInput,
    ) -> Result<NotificationActionOutput, AppError> {
        let targets = [
            input.identity.app_id.as_deref(),
            input.identity.app_name.as_deref(),
        ];
        self.enforce_v0792_host_gates(ctx, true, &targets).await?;
        self.audit_v0792_record(ctx, AppMethod::Click, None, false);
        let Ok(inner) = tokio::time::timeout_at(ctx.deadline, self.inner.lock()).await else {
            return Err(not_sent(
                "timeout",
                "Another app call held computer use until this call's time ran out.",
                "Retry when computer use is idle.",
            ));
        };
        self.enforce_v0792_sync_gates(ctx, true, &targets)?;
        let driver = self.active_driver_for_v0792(&inner)?;
        let res =
            match tokio::time::timeout_at(ctx.deadline, driver.notification_action(input)).await {
                Ok(inner_res) => inner_res.map_err(map_v0792_cua_error),
                Err(_) => Err(AppError::new(
                    "unknown_outcome",
                    "Notification action timed out before the driver answered; it may have fired.",
                    Effect::Unknown,
                )
                .with_next_step("List notifications again before retrying.")),
            };
        let effect = match &res {
            Ok(_) => Effect::Started,
            Err(e) => e.effect(),
        };
        self.audit_v0792_record(ctx, AppMethod::Click, Some(effect), res.is_ok());
        res
    }

    /// Host-gated desktop notification dismissal (`dismiss_notification`).
    pub async fn dismiss_notification(
        &self,
        ctx: &AppCallCtx,
        input: &DismissNotificationInput,
    ) -> Result<DismissNotificationOutput, AppError> {
        let targets = [
            input.identity.app_id.as_deref(),
            input.identity.app_name.as_deref(),
        ];
        self.enforce_v0792_host_gates(ctx, true, &targets).await?;
        self.audit_v0792_record(ctx, AppMethod::Click, None, false);
        let Ok(inner) = tokio::time::timeout_at(ctx.deadline, self.inner.lock()).await else {
            return Err(not_sent(
                "timeout",
                "Another app call held computer use until this call's time ran out.",
                "Retry when computer use is idle.",
            ));
        };
        self.enforce_v0792_sync_gates(ctx, true, &targets)?;
        let driver = self.active_driver_for_v0792(&inner)?;
        let res = match tokio::time::timeout_at(ctx.deadline, driver.dismiss_notification(input))
            .await
        {
            Ok(inner_res) => inner_res.map_err(map_v0792_cua_error),
            Err(_) => Err(AppError::new(
                "unknown_outcome",
                "Notification dismissal timed out before the driver answered; it may have fired.",
                Effect::Unknown,
            )
            .with_next_step("List notifications again before retrying.")),
        };
        let effect = match &res {
            Ok(_) => Effect::Started,
            Err(e) => e.effect(),
        };
        self.audit_v0792_record(ctx, AppMethod::Click, Some(effect), res.is_ok());
        res
    }
}
