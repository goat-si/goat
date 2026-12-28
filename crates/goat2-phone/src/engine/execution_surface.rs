//! Fail-closed `phone.openUrl` and `phone.clipboard` execution on [`CommandEngine`].

use super::*;
use crate::guards::{goat_link_apps, takes_goat_link, validate_open_url};
use crate::protocol::{ClipboardAction, ClipboardCapabilityScope, MAX_CLIPBOARD_BYTES};

impl CommandEngine {
    /// Probes the local driver's live screen context (`foregroundBundle`, `orientation`) right
    /// before a screenshot capture so callers can detect mid-capture app switches or rotations.
    pub(crate) async fn probe_screen_context(&self, device_id: &str) -> Option<Value> {
        let driver = {
            let state = self.state.lock().await;
            state.sessions.get(device_id).map(|s| Arc::clone(&s.driver))
        }?;
        let obs = driver.peek_observation(device_id).await.ok()?;
        let orientation = match obs.orientation {
            crate::protocol::Orientation::Portrait => "portrait",
            crate::protocol::Orientation::PortraitUpsideDown => "portrait_upside_down",
            crate::protocol::Orientation::LandscapeLeft => "landscape_left",
            crate::protocol::Orientation::LandscapeRight => "landscape_right",
        };
        Some(json!({
            "foregroundBundle": obs.foreground_bundle,
            "orientation": orientation,
        }))
    }

    /// Executes `phone.openUrl` with strict URL scheme validation, lock/curtain/secure-screen
    /// fences, and protected-app handler blocking (fail-closed on unknown/denied handlers).
    pub(super) async fn execute_open_url(
        &self,
        target: &CommandTarget,
        url: String,
        target_bundle_id: Option<String>,
    ) -> CommandReceipt {
        let device_id = target.device_id.as_str();
        let method = "phone.openUrl";

        let url_policy = self.url_policy();
        let validated = match validate_open_url(&url, &url_policy) {
            Ok(v) => v,
            Err(err) => {
                return refused(
                    None,
                    err.code(),
                    json!({ "method": method, "code": err.code() }),
                );
            }
        };

        let curtain_before = self.privacy_curtain.snapshot(device_id);
        if curtain_before.active {
            return refused(
                None,
                "privacy_curtain_active",
                json!({ "method": method, "reason": "privacy curtain is active" }),
            );
        }

        let (driver, platform, last_obs, active_epoch, call_id) = {
            let mut state = self.state.lock().await;
            if state.emergency_stopped
                || state
                    .sessions
                    .get(device_id)
                    .is_some_and(|s| s.emergency_stopped)
            {
                return refused(None, "emergency_stopped", json!({ "method": method }));
            }
            if let Some(err) = state.away(device_id) {
                return refused_by(None, method, &err);
            }
            let Some(lock) = state.locks.get(device_id).cloned() else {
                return refused(None, "device_not_found", json!({ "method": method }));
            };
            if !lock.paused
                && let Err(err) = target.check_pause()
            {
                return refused_by(None, method, &err);
            }
            let active_epoch = if let Some(expected) = target.control_epoch {
                if let Err(denied) = state.locks.validate_epoch_detailed(device_id, expected) {
                    return refused(
                        None,
                        denied.error_code(),
                        json!({ "method": method, "reason": denied.to_string() }),
                    );
                }
                expected
            } else if lock.paused {
                return refused(None, "control_paused", json!({ "method": method }));
            } else if !lock.allow_control {
                return refused(None, "control_locked", json!({ "method": method }));
            } else {
                lock.control_epoch
            };
            let call_id = state.alloc_call_id();
            let Some(session) = state.sessions.get(device_id) else {
                return refused(None, "device_not_found", json!({ "method": method }));
            };
            if session.taint.is_tainted() {
                return refused(None, "tainted_session", json!({ "method": method }));
            }
            if session.wait_auth.is_pending() {
                return refused(None, "wait_auth_pending", json!({ "method": method }));
            }
            (
                Arc::clone(&session.driver),
                session.descriptor.platform,
                session.last_observation.clone(),
                active_epoch,
                call_id,
            )
        };

        let active_snapshot = last_obs.as_ref().map(|o| o.snapshot_id.clone());

        // Fail closed when device is locked or lock state is unknown.
        match driver.lock_state(device_id).await {
            Ok(LockStateReport::Unlocked) => {}
            Err(err @ PhoneError::Disconnected { .. }) => {
                return refused_by(active_snapshot, method, &err);
            }
            Ok(LockStateReport::Locked | LockStateReport::Unknown) | Err(_) => {
                return refused(
                    active_snapshot,
                    "device_locked",
                    json!({ "method": method }),
                );
            }
        }
        if last_obs.as_ref().is_some_and(|o| o.locked == Some(true)) {
            return refused(
                active_snapshot,
                "device_locked",
                json!({ "method": method }),
            );
        }
        if last_obs.as_ref().is_some_and(|o| o.secure_screen_detected) {
            return refused(
                active_snapshot,
                "secure_screen_detected",
                json!({ "method": method }),
            );
        }

        if target_bundle_id
            .as_deref()
            .is_some_and(|b| !b.trim().is_empty() && !crate::guards::is_exact_bundle_id(b))
        {
            return refused(
                active_snapshot,
                "invalid_argument",
                json!({ "method": method, "reason": crate::guards::BUNDLE_ID_REQUIRED }),
            );
        }

        // Check explicit target bundle if supplied.
        if let Some(bundle) = target_bundle_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(denial) = self.check_bundle_denied(
                device_id,
                platform,
                bundle,
                method,
                active_snapshot.clone(),
            )
        {
            return denial;
        }

        // Resolve handler app from driver and fail closed if handler is protected or resolution fails.
        let resolved_handler = match driver
            .resolve_url_handler(device_id, &validated.normalized)
            .await
        {
            Ok(handler) => handler,
            Err(_) => {
                return refused(
                    active_snapshot,
                    "url_handler_blocked",
                    json!({ "method": method, "code": "url_handler_blocked" }),
                );
            }
        };
        // A GOAT link goes to a GOAT app that registers it, or nowhere.
        if let Some(apps) = goat_link_apps(&validated.scheme) {
            let given =
                |app: &Option<String>| app.as_deref().is_some_and(|app| !app.trim().is_empty());
            let fits =
                |app: &Option<String>| app.as_deref().is_some_and(|app| takes_goat_link(apps, app));
            if !fits(&resolved_handler) || (given(&target_bundle_id) && !fits(&target_bundle_id)) {
                return refused(
                    active_snapshot,
                    "url_handler_blocked",
                    json!({ "method": method, "code": "url_handler_blocked" }),
                );
            }
        }
        if let Some(handler_bundle) = resolved_handler
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(denial) = self.check_bundle_denied(
                device_id,
                platform,
                handler_bundle,
                method,
                active_snapshot.clone(),
            )
        {
            return denial;
        }

        // Require a live non-locked, non-secure observation of a known allowed foreground app so
        // app switches or lock transitions between observations never slip past `phone.openUrl`.
        let live_obs = match driver.peek_observation(device_id).await {
            Ok(obs) => obs,
            Err(err) => return screen_unknown(active_snapshot, method, &err),
        };
        if live_obs.locked != Some(false) {
            return refused(
                active_snapshot,
                "device_locked",
                json!({ "method": method }),
            );
        }
        if live_obs.secure_screen_detected {
            return refused(
                active_snapshot,
                "secure_screen_detected",
                json!({ "method": method, "code": "secure_screen_detected" }),
            );
        }
        let Some(fg) = live_obs
            .foreground_bundle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return refused(
                active_snapshot,
                "foreground_app_unknown",
                json!({ "method": method, "code": "foreground_app_unknown" }),
            );
        };
        if let Some(denial) =
            self.check_bundle_denied(device_id, platform, fg, method, active_snapshot.clone())
        {
            return denial;
        }

        // Re-check curtain epoch and all state fences right before dispatch to close TOCTOU
        // window across async driver awaits.
        if let Err(code) = self
            .recheck_pre_dispatch_fences(device_id, active_epoch, curtain_before, None)
            .await
        {
            return refused(
                active_snapshot,
                code,
                json!({ "method": method, "reason": "safety fence changed before openUrl" }),
            );
        }

        let detail = json!({
            "method": method,
            "scheme": validated.scheme,
            "handlerBundleId": resolved_handler.or(target_bundle_id),
        });
        let res = driver
            .send_command(
                device_id,
                DriverCommand::OpenUrl {
                    url: validated.normalized,
                },
                active_epoch,
            )
            .await;
        self.finalize_effect(
            device_id,
            method,
            active_epoch,
            call_id,
            active_snapshot,
            detail,
            res,
        )
        .await
    }

    /// Executes `phone.clipboard` with strict explicit capability scoping and fail-closed
    /// lock, privacy curtain, secure screen, and protected-app enforcement.
    pub(super) async fn execute_clipboard(
        &self,
        target: &CommandTarget,
        action: ClipboardAction,
        text: Option<String>,
        requested_scope: Option<ClipboardCapabilityScope>,
    ) -> CommandReceipt {
        let device_id = target.device_id.as_str();
        let method = "phone.clipboard";

        // Validate arguments strictly before any side effect or capability disclosure.
        match action {
            ClipboardAction::Read => {
                if text.is_some() {
                    return refused(
                        None,
                        "invalid_argument",
                        json!({ "method": method, "reason": "clipboard read does not accept text" }),
                    );
                }
            }
            ClipboardAction::Write => {
                let Some(payload) = text.as_deref() else {
                    return refused(
                        None,
                        "invalid_argument",
                        json!({ "method": method, "reason": "clipboard write requires text" }),
                    );
                };
                if payload.len() > MAX_CLIPBOARD_BYTES || payload.contains('\0') {
                    return refused(
                        None,
                        "invalid_argument",
                        json!({ "method": method, "reason": "clipboard text exceeds limit or contains NUL" }),
                    );
                }
            }
        }

        // Enforce explicit capability scoping (caller scope can only narrow, never escalate).
        let host_scope = self.clipboard_scope();
        let effective_scope = match requested_scope {
            Some(scope) => host_scope.intersect(scope),
            None => host_scope,
        };
        if !effective_scope.allows(action) {
            return refused(
                None,
                "clipboard_scope_denied",
                json!({ "method": method, "code": "clipboard_scope_denied" }),
            );
        }

        let curtain_before = self.privacy_curtain.snapshot(device_id);
        if curtain_before.active {
            return refused(
                None,
                "privacy_curtain_active",
                json!({ "method": method, "reason": "privacy curtain is active" }),
            );
        }

        let (driver, platform, last_obs, active_epoch, call_id) = {
            let mut state = self.state.lock().await;
            if state.emergency_stopped
                || state
                    .sessions
                    .get(device_id)
                    .is_some_and(|s| s.emergency_stopped)
            {
                return refused(None, "emergency_stopped", json!({ "method": method }));
            }
            if let Some(err) = state.away(device_id) {
                return refused_by(None, method, &err);
            }
            let Some(lock) = state.locks.get(device_id).cloned() else {
                return refused(None, "device_not_found", json!({ "method": method }));
            };
            if !lock.paused
                && let Err(err) = target.check_pause()
            {
                return refused_by(None, method, &err);
            }
            let active_epoch = if matches!(action, ClipboardAction::Write) {
                if let Some(expected) = target.control_epoch {
                    if let Err(denied) = state.locks.validate_epoch_detailed(device_id, expected) {
                        return refused(
                            None,
                            denied.error_code(),
                            json!({ "method": method, "reason": denied.to_string() }),
                        );
                    }
                    expected
                } else if lock.paused {
                    return refused(None, "control_paused", json!({ "method": method }));
                } else if !lock.allow_control {
                    return refused(None, "control_locked", json!({ "method": method }));
                } else {
                    lock.control_epoch
                }
            } else {
                if lock.paused {
                    return refused(None, "control_paused", json!({ "method": method }));
                }
                lock.control_epoch
            };
            let call_id = state.alloc_call_id();
            let Some(session) = state.sessions.get(device_id) else {
                return refused(None, "device_not_found", json!({ "method": method }));
            };
            if session.taint.is_tainted() {
                return refused(None, "tainted_session", json!({ "method": method }));
            }
            if session.wait_auth.is_pending() {
                return refused(None, "wait_auth_pending", json!({ "method": method }));
            }
            (
                Arc::clone(&session.driver),
                session.descriptor.platform,
                session.last_observation.clone(),
                active_epoch,
                call_id,
            )
        };

        let active_snapshot = last_obs.as_ref().map(|o| o.snapshot_id.clone());

        // Must be explicitly unlocked (fail-closed on Locked or Unknown).
        match driver.lock_state(device_id).await {
            Ok(LockStateReport::Unlocked) => {}
            Err(err @ PhoneError::Disconnected { .. }) => {
                return refused_by(active_snapshot, method, &err);
            }
            Ok(LockStateReport::Locked | LockStateReport::Unknown) | Err(_) => {
                return refused(
                    active_snapshot,
                    "device_locked",
                    json!({ "method": method }),
                );
            }
        }

        // Require a live non-locked, non-secure, non-password observation of an allowed foreground
        // app so app switches or password prompts after an earlier observe never leak clipboard data.
        let live_obs = match driver.peek_observation(device_id).await {
            Ok(obs) => obs,
            Err(err) => return screen_unknown(active_snapshot, method, &err),
        };
        if live_obs.locked != Some(false) {
            return refused(
                active_snapshot,
                "device_locked",
                json!({ "method": method }),
            );
        }
        if live_obs.secure_screen_detected
            || live_obs.has_password_field
            || live_obs.elements.iter().any(|el| el.is_secure)
        {
            return refused(
                active_snapshot,
                "secure_screen_detected",
                json!({ "method": method, "code": "secure_screen_detected" }),
            );
        }
        let Some(fg) = live_obs
            .foreground_bundle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return refused(
                active_snapshot,
                "foreground_app_unknown",
                json!({ "method": method, "code": "foreground_app_unknown" }),
            );
        };
        if let Some(denial) =
            self.check_bundle_denied(device_id, platform, fg, method, active_snapshot.clone())
        {
            return denial;
        }

        match action {
            ClipboardAction::Read => {
                if let Err(code) = self.recheck_read_fences(device_id, curtain_before).await {
                    return refused(active_snapshot, code, json!({ "method": method }));
                }
                let read_res = driver.read_clipboard(device_id).await;
                let curtain_after = self.privacy_curtain.snapshot(device_id);
                if curtain_after.active || curtain_after != curtain_before {
                    return refused(
                        active_snapshot,
                        "privacy_curtain_active",
                        json!({ "method": method }),
                    );
                }
                if !matches!(
                    driver.lock_state(device_id).await,
                    Ok(LockStateReport::Unlocked)
                ) {
                    return refused(
                        active_snapshot,
                        "device_locked",
                        json!({ "method": method }),
                    );
                }
                match read_res {
                    Ok(content) => CommandReceipt {
                        verdict: CommandVerdict::Confirmed,
                        effect: ActionEffect::Done,
                        snapshot_id: active_snapshot,
                        error_code: None,
                        nothing_sent: false,
                        detail: json!({
                            "method": method,
                            "action": "read",
                            "text": content,
                            "textLength": content.chars().count(),
                        }),
                    },
                    Err(PhoneError::Unimplemented(_)) => refused(
                        active_snapshot,
                        "clipboard_unsupported",
                        json!({ "method": method, "code": "clipboard_unsupported" }),
                    ),
                    Err(err) => refused(
                        active_snapshot,
                        error_code_for(&err),
                        json!({ "method": method }),
                    ),
                }
            }
            ClipboardAction::Write => {
                let payload = text.unwrap_or_default();
                let detail = json!({
                    "method": method,
                    "action": "write",
                    "textLength": payload.chars().count(),
                });
                if let Err(code) = self
                    .recheck_pre_dispatch_fences(device_id, active_epoch, curtain_before, None)
                    .await
                {
                    return refused(active_snapshot, code, json!({ "method": method }));
                }
                let res = driver
                    .write_clipboard(device_id, &payload, active_epoch)
                    .await;
                // Never echo clipboard payload text from a driver error.
                let res = match res {
                    Err(PhoneError::Unimplemented(_)) => {
                        return refused(active_snapshot, "clipboard_unsupported", detail);
                    }
                    Err(err) if !matches!(err, PhoneError::Transport(_)) => {
                        return refused(active_snapshot, error_code_for(&err), detail);
                    }
                    other => other,
                };
                self.finalize_effect(
                    device_id,
                    method,
                    active_epoch,
                    call_id,
                    active_snapshot,
                    detail,
                    res,
                )
                .await
            }
        }
    }

    async fn recheck_read_fences(
        &self,
        device_id: &str,
        curtain_before: crate::guards::CurtainSnapshot,
    ) -> Result<(), &'static str> {
        let curtain_now = self.privacy_curtain.snapshot(device_id);
        if curtain_now.active || curtain_now != curtain_before {
            return Err("privacy_curtain_active");
        }
        let state = self.state.lock().await;
        if state.emergency_stopped
            || state
                .sessions
                .get(device_id)
                .is_some_and(|s| s.emergency_stopped)
        {
            return Err("emergency_stopped");
        }
        let Some(lock) = state.locks.get(device_id) else {
            return Err("device_not_found");
        };
        if lock.paused {
            return Err("control_paused");
        }
        let Some(session) = state.sessions.get(device_id) else {
            return Err("device_not_found");
        };
        if session.taint.is_tainted() {
            return Err("tainted_session");
        }
        if session.wait_auth.is_pending() {
            return Err("wait_auth_pending");
        }
        Ok(())
    }

    fn check_bundle_denied(
        &self,
        device_id: &str,
        platform: Platform,
        bundle: &str,
        method: &'static str,
        active_snapshot: Option<SnapshotId>,
    ) -> Option<CommandReceipt> {
        if self.is_protected_app(bundle) {
            return Some(refused(
                active_snapshot,
                "hard_denied_app",
                json!({ "method": method, "code": "hard_denied_app" }),
            ));
        }
        let policy_ctx = PolicyContext {
            device_id: device_id.to_owned(),
            platform,
            foreground_bundle: Some(bundle.to_owned()),
            allow_control: true,
            method: method.to_owned(),
            is_mutating: true,
            secret_handle: None,
        };
        match self.policy_guard.evaluate(&policy_ctx) {
            PolicyDecision::Allow | PolicyDecision::RequireSecret { .. } => None,
            PolicyDecision::Deny { code, .. } => {
                let err_code = if code == "hard_denied_app" || code == "blocked_bundle" {
                    "hard_denied_app"
                } else {
                    "policy_denied"
                };
                Some(refused(
                    active_snapshot,
                    err_code,
                    json!({ "method": method, "code": code }),
                ))
            }
            PolicyDecision::RequireHuman { .. } => Some(refused(
                active_snapshot,
                "wait_auth_required",
                json!({ "method": method }),
            )),
        }
    }
}
