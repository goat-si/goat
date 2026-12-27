//! Authentication, observation, and live input.

use super::*;

impl CommandEngine {
    pub async fn begin_wait_auth(
        &self,
        device_id: &str,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<WaitAuthIssue, PhoneError> {
        let (driver, release, debt) = {
            let state = self.state.lock().await;
            state
                .sessions
                .get(device_id)
                .map(|s| {
                    (
                        Arc::clone(&s.driver),
                        Arc::clone(&s.release),
                        s.release.owe(),
                    )
                })
                .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?
        };
        let _ = release.settle(driver, device_id, debt).await;
        let mut state = self.state.lock().await;
        let session = state
            .sessions
            .get_mut(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        let fg = session
            .last_observation
            .as_ref()
            .and_then(|o| o.foreground_bundle.clone());
        Ok(session
            .wait_auth
            .begin(device_id, fg.as_deref(), reason, timeout_ms))
    }

    pub async fn pending_wait_auth(
        &self,
        device_id: &str,
    ) -> Result<Option<WaitAuthChallenge>, PhoneError> {
        let state = self.state.lock().await;
        let session = state
            .sessions
            .get(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        Ok(session.wait_auth.pending_challenge().cloned())
    }

    /// Opens a `wait_auth` challenge only when none is pending (`Ok(None)` otherwise), checked and
    /// opened under one lock. Unlike [`Self::begin_wait_auth`] it leaves the HID release to the
    /// caller, so the caller can classify that release's outcome.
    pub async fn try_begin_wait_auth(
        &self,
        device_id: &str,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<Option<WaitAuthIssue>, PhoneError> {
        let mut state = self.state.lock().await;
        let session = state
            .sessions
            .get_mut(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        if session.wait_auth.is_pending() {
            return Ok(None);
        }
        let fg = session
            .last_observation
            .as_ref()
            .and_then(|o| o.foreground_bundle.clone());
        Ok(Some(session.wait_auth.begin(
            device_id,
            fg.as_deref(),
            reason,
            timeout_ms,
        )))
    }

    /// Withdraws the pending challenge `challenge_id` on `device_id` (see
    /// [`WaitAuthController::withdraw`]); `false` when it is no longer pending.
    pub async fn withdraw_wait_auth(&self, device_id: &str, challenge_id: &str) -> bool {
        let mut state = self.state.lock().await;
        state
            .sessions
            .get_mut(device_id)
            .is_some_and(|session| session.wait_auth.withdraw(challenge_id))
    }

    pub async fn resume_wait_auth(
        &self,
        device_id: &str,
        resume_token: &str,
        intent_digest: &str,
    ) -> CommandReceipt {
        let mut state = self.state.lock().await;
        let Some(session) = state.sessions.get_mut(device_id) else {
            return refused(
                None,
                "device_not_found",
                json!({ "method": "phone.resumeAuth", "deviceId": device_id }),
            );
        };
        let active_snapshot = session
            .last_observation
            .as_ref()
            .map(|o| o.snapshot_id.clone());
        match session
            .wait_auth
            .verify_and_consume(resume_token, intent_digest)
        {
            Ok(resumed) => CommandReceipt {
                verdict: CommandVerdict::Confirmed,
                effect: ActionEffect::Done,
                snapshot_id: active_snapshot,
                error_code: None,
                nothing_sent: false,
                detail: json!({
                    "method": "phone.resumeAuth",
                    "deviceId": device_id,
                    "challengeId": resumed.challenge_id,
                    "intentDigest": resumed.intent_digest,
                    "resumedAtMs": resumed.resumed_at_ms,
                }),
            },
            Err(rej) => CommandReceipt {
                verdict: rej.verdict(),
                effect: rej.effect(),
                snapshot_id: active_snapshot,
                error_code: Some(rej.error_code().to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.resumeAuth",
                    "deviceId": device_id,
                    "rejection": rej,
                }),
            },
        }
    }

    pub async fn dispatch_live_input(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
    ) -> Result<ActionEffect, PhoneError> {
        match &event {
            LiveInputEvent::TouchBegin { x, y, .. }
            | LiveInputEvent::TouchMove { x, y, .. }
            | LiveInputEvent::TouchEnd { x, y, .. }
                if !x.is_finite() || !y.is_finite() =>
            {
                return Err(PhoneError::InvalidArgument(
                    "live touch coordinates must be finite".to_owned(),
                ));
            }
            _ => {}
        }
        let curtain_before = self.privacy_curtain.snapshot(device_id);
        if curtain_before.active {
            return Err(PhoneError::ControlLocked(
                "privacy curtain active; live input blocked".to_owned(),
            ));
        }

        let lifts_touch = event.lifts_touch();
        let is_cancel = matches!(event, LiveInputEvent::TouchCancel { .. });

        self.settle_release_before_input(device_id).await;
        let (driver, platform, last_obs, call_id) = {
            let mut state = self.state.lock().await;
            if state.emergency_stopped
                || state
                    .sessions
                    .get(device_id)
                    .is_some_and(|s| s.emergency_stopped)
            {
                return Err(PhoneError::ControlLocked(
                    "emergency stop is active; resume and re-claim control first".to_owned(),
                ));
            }
            state.locks.validate_epoch(device_id, control_epoch)?;
            let call_id = state.alloc_call_id();
            let session = state
                .sessions
                .get(device_id)
                .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
            if session.taint.is_tainted() || session.release.is_owed() {
                return Err(PhoneError::TaintedSession {
                    call_id: 0,
                    reason: "session is tainted; observe and clear_taint before live input"
                        .to_owned(),
                });
            }
            // Lifting a finger stays allowed during a handoff, so a touch already down can end.
            if session.wait_auth.is_pending() && !lifts_touch {
                return Err(PhoneError::ControlLocked(
                    "human authentication handoff is pending".to_owned(),
                ));
            }
            if !is_cancel
                && let Some(obs) = session.last_observation.as_ref()
                && (obs.secure_screen_detected || obs.locked == Some(true))
            {
                return Err(PhoneError::ControlLocked(
                    "secure screen or lockscreen active; live input blocked".to_owned(),
                ));
            }
            (
                Arc::clone(&session.driver),
                session.descriptor.platform,
                session.last_observation.clone(),
                call_id,
            )
        };

        if !is_cancel {
            // Preserve fail-closed policy when no prior observation exists (e.g. DenylistPolicyGuard
            // requires an explicit observe() before live input).
            if last_obs.is_none() {
                let pre_ctx = PolicyContext {
                    device_id: device_id.to_owned(),
                    platform,
                    foreground_bundle: None,
                    allow_control: true,
                    method: "live_input".to_owned(),
                    is_mutating: true,
                    secret_handle: None,
                };
                match self.policy_guard.evaluate(&pre_ctx) {
                    PolicyDecision::Allow | PolicyDecision::RequireSecret { .. } => {}
                    PolicyDecision::Deny { code, reason } => {
                        return Err(PhoneError::PolicyDenied { code, reason });
                    }
                    PolicyDecision::RequireHuman { reason, .. } => {
                        return Err(PhoneError::ControlLocked(reason));
                    }
                }
            }
            // Every non-cancel live input event (including TouchMove and TouchEnd) runs a fresh
            // non-mutating live foreground/security probe so mid-gesture app switches, locks, or
            // newly-appeared secure screens/fields fail closed before reaching the driver.
            let live_obs =
                driver
                    .peek_observation(device_id)
                    .await
                    .map_err(|_| PhoneError::PolicyDenied {
                        code: "foreground_app_unknown".to_owned(),
                        reason: "live foreground probe failed before live input".to_owned(),
                    })?;
            if live_obs.secure_screen_detected || live_obs.locked == Some(true) {
                return Err(PhoneError::ControlLocked(
                    "secure screen or lockscreen active; live input blocked".to_owned(),
                ));
            }
            let Some(live_fg) = live_obs
                .foreground_bundle
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(PhoneError::PolicyDenied {
                    code: "foreground_app_unknown".to_owned(),
                    reason: "foreground bundle unknown before live input".to_owned(),
                });
            };
            if self.is_protected_app(live_fg) {
                return Err(PhoneError::PolicyDenied {
                    code: "hard_denied_app".to_owned(),
                    reason: format!("foreground app {live_fg} is protected"),
                });
            }
            let policy_ctx = PolicyContext {
                device_id: device_id.to_owned(),
                platform,
                foreground_bundle: Some(live_fg.to_owned()),
                allow_control: true,
                method: "live_input".to_owned(),
                is_mutating: true,
                secret_handle: None,
            };
            match self.policy_guard.evaluate(&policy_ctx) {
                PolicyDecision::Allow | PolicyDecision::RequireSecret { .. } => {}
                PolicyDecision::Deny { code, reason } => {
                    return Err(PhoneError::PolicyDenied { code, reason });
                }
                PolicyDecision::RequireHuman { reason, .. } => {
                    return Err(PhoneError::ControlLocked(reason));
                }
            }
            if let Some(prev_fg) = last_obs
                .as_ref()
                .and_then(|o| o.foreground_bundle.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !prev_fg.eq_ignore_ascii_case(live_fg)
            {
                return Err(PhoneError::PolicyDenied {
                    code: "foreground_changed".to_owned(),
                    reason: format!("foreground switched from {prev_fg} to {live_fg}"),
                });
            }
            let check_event_surface = |obs: &Observation| -> Result<(), PhoneError> {
                match &event {
                    LiveInputEvent::TouchBegin { x, y, .. }
                    | LiveInputEvent::TouchMove { x, y, .. }
                    | LiveInputEvent::TouchEnd { x, y, .. }
                        if point_hits_secure_element(obs, *x, *y) =>
                    {
                        Err(PhoneError::PolicyDenied {
                            code: "secure_element_blocked".to_owned(),
                            reason: "touch intersects secure element".to_owned(),
                        })
                    }
                    LiveInputEvent::Text { .. }
                        if has_secure_field(obs) || obs.has_password_field =>
                    {
                        Err(PhoneError::PolicyDenied {
                            code: "secure_field_requires_fill_secret".to_owned(),
                            reason: "secure field visible; use phone.fillSecret".to_owned(),
                        })
                    }
                    _ => Ok(()),
                }
            };
            check_event_surface(&live_obs)?;
            if let Some(obs) = last_obs.as_ref() {
                check_event_surface(obs)?;
            }
        }

        // Final TOCTOU recheck immediately before dispatching live input across the async probe.
        let curtain_now = self.privacy_curtain.snapshot(device_id);
        if curtain_now.active || curtain_now != curtain_before {
            return Err(PhoneError::ControlLocked(
                "privacy curtain changed before live input".to_owned(),
            ));
        }
        {
            let state = self.state.lock().await;
            if state.emergency_stopped
                || state
                    .sessions
                    .get(device_id)
                    .is_some_and(|s| s.emergency_stopped)
            {
                return Err(PhoneError::ControlLocked(
                    "emergency stop is active; resume and re-claim control first".to_owned(),
                ));
            }
            state.locks.validate_epoch(device_id, control_epoch)?;
            let session = state
                .sessions
                .get(device_id)
                .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
            if session.taint.is_tainted() || session.release.is_owed() {
                return Err(PhoneError::TaintedSession {
                    call_id: 0,
                    reason: "session is tainted; observe and clear_taint before live input"
                        .to_owned(),
                });
            }
            if session.wait_auth.is_pending() && !lifts_touch {
                return Err(PhoneError::ControlLocked(
                    "human authentication handoff is pending".to_owned(),
                ));
            }
        }

        let active_snapshot = last_obs.as_ref().map(|o| o.snapshot_id.clone());
        let outcome = driver
            .send_live_input(device_id, event, control_epoch)
            .await;
        if matches!(
            outcome,
            Ok(ActionEffect::Unknown) | Err(PhoneError::Transport(_))
        ) {
            let mut state = self.state.lock().await;
            if let Some(session) = state.sessions.get_mut(device_id) {
                session.taint.record_effect(
                    call_id,
                    control_epoch,
                    active_snapshot,
                    ActionEffect::Unknown,
                    "wire outcome unknown during live input",
                );
            }
        }
        outcome
    }

    /// One observation through the engine: the receipt the `Observe` command returns, with the
    /// session's last observation, orientation and lock state updated. Waits poll through this so a
    /// snapshot they return is the engine's current one.
    pub(super) async fn observe_receipt(
        &self,
        device_id: &str,
        method: &'static str,
    ) -> CommandReceipt {
        self.read_screen(device_id, method, true).await
    }

    /// One read of the screen that leaves the session's last observation, and so its refs, in place.
    pub(crate) async fn peek(&self, device_id: &str) -> CommandReceipt {
        self.read_screen(device_id, "phone.observe", false).await
    }

    async fn read_screen(
        &self,
        device_id: &str,
        method: &'static str,
        keep: bool,
    ) -> CommandReceipt {
        let driver = {
            let state = self.state.lock().await;
            let Some(session) = state.sessions.get(device_id) else {
                return refused(
                    None,
                    "device_not_found",
                    json!({ "method": method, "deviceId": device_id }),
                );
            };
            Arc::clone(&session.driver)
        };
        let obs_res = if keep {
            driver.observe(device_id).await
        } else {
            driver.peek_observation(device_id).await
        };
        match obs_res {
            Ok(obs) => {
                let curtain_active = self.privacy_curtain.is_active(device_id);
                let snap = obs.snapshot_id.clone();
                let mut detail = json!({
                    "method": method,
                    "deviceId": obs.device_id,
                    "snapshotId": obs.snapshot_id,
                    "platform": obs.platform,
                    "orientation": obs.orientation,
                    "foregroundBundle": obs.foreground_bundle,
                    "locked": obs.locked,
                    "secureScreenDetected": obs.secure_screen_detected,
                    "privacyCurtainActive": curtain_active,
                    "elements": obs.elements,
                });
                if let (Some(vw), Some(vh)) = (obs.viewport_width, obs.viewport_height)
                    && vw.is_finite()
                    && vh.is_finite()
                    && vw > 0.0
                    && vh > 0.0
                    && let Some(obj) = detail.as_object_mut()
                {
                    obj.insert("viewportWidth".into(), json!(vw));
                    obj.insert("viewportHeight".into(), json!(vh));
                }
                if let Some(ref kb) = obs.keyboard_summary
                    && let Some(obj) = detail.as_object_mut()
                {
                    obj.insert("keyboardSummary".into(), json!(kb));
                }
                let mut state = self.state.lock().await;
                if keep && let Some(session) = state.sessions.get_mut(device_id) {
                    session.descriptor.orientation = obs.orientation;
                    session.descriptor.locked = obs.locked;
                    session.last_observation = Some(obs);
                }
                CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: Some(snap),
                    error_code: None,
                    nothing_sent: false,
                    detail,
                }
            }
            Err(err) => refused_by(None, method, &err),
        }
    }
}
