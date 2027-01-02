//! Command execution and effect accounting.

use super::*;

impl CommandEngine {
    pub async fn execute_one(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
    ) -> CommandReceipt {
        self.execute_one_with_secret_provider(target, command, None)
            .await
    }

    /// [Self::execute_one] with a per-call [`SecretProvider`] for `FillSecret` (a host-held
    /// one-use ref) in place of the engine's own provider. The provider is asked only after every
    /// fence passed, so a refused call never resolves (or spends) the secret.
    pub async fn execute_one_with_secret_provider(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
        secret_override: Option<Arc<dyn SecretProvider>>,
    ) -> CommandReceipt {
        let target = target.into().fenced(&self.privacy_curtain);
        let device_id = target.device_id.as_str();
        let method = command.method_name();

        if let PhoneCommand::Observe = &command {
            return self.observe_receipt(device_id, method).await;
        }

        if let PhoneCommand::OpenUrl {
            url,
            target_bundle_id,
        } = command
        {
            return self.execute_open_url(&target, url, target_bundle_id).await;
        }

        if let PhoneCommand::Clipboard {
            action,
            text,
            scope,
        } = command
        {
            return self.execute_clipboard(&target, action, text, scope).await;
        }

        if let PhoneCommand::ReleaseHid = &command {
            let (driver, release, debt) = {
                let state = self.state.lock().await;
                let Some(session) = state.sessions.get(device_id) else {
                    return refused(None, "device_not_found", json!({ "method": method }));
                };
                (
                    Arc::clone(&session.driver),
                    Arc::clone(&session.release),
                    session.release.owe(),
                )
            };
            return match release.settle(driver, device_id, debt).await {
                Ok(()) => CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: None,
                    error_code: None,
                    nothing_sent: false,
                    detail: json!({ "method": method }),
                },
                // Errors raised before anything reached the device are refusals; any other
                // failure (transport, driver) leaves the release's effect unknown.
                Err(err) if release_never_left(&err) => refused(
                    None,
                    error_code_for(&err),
                    json!({ "method": method, "reason": err.to_string() }),
                ),
                Err(err) => {
                    // The release may have reached the device: taint the session so later input is
                    // refused until an observation taken after the release clears it.
                    self.record_release_taint(device_id, target.control_epoch.unwrap_or(0))
                        .await;
                    unverifiable(None, error_code_for(&err), method)
                }
            };
        }

        if let PhoneCommand::WaitStable {
            stable_ms,
            timeout_ms,
            ignore,
        } = &command
        {
            let curtain = Arc::clone(&self.privacy_curtain);
            return crate::wait::wait_until_stable_filtered(
                method,
                *stable_ms,
                *timeout_ms,
                ignore,
                || self.observe_receipt(device_id, "phone.observe"),
                || curtain.snapshot(device_id),
            )
            .await;
        }

        if let PhoneCommand::WaitAuth { reason, timeout_ms } = &command {
            return match self.begin_wait_auth(device_id, reason, *timeout_ms).await {
                Ok(issue) => CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: None,
                    error_code: None,
                    nothing_sent: false,
                    detail: json!({
                        "method": method,
                        "challengeId": issue.challenge.challenge_id,
                        "intentDigest": issue.challenge.intent_digest,
                        "reason": issue.challenge.reason,
                        "timeoutMs": issue.challenge.timeout_ms,
                    }),
                },
                Err(err) => refused(
                    None,
                    error_code_for(&err),
                    json!({ "method": method, "reason": err.to_string() }),
                ),
            };
        }

        if let PhoneCommand::WaitFor { text, timeout_ms }
        | PhoneCommand::WaitGone { text, timeout_ms } = &command
        {
            let mode = if matches!(command, PhoneCommand::WaitFor { .. }) {
                crate::wait::WaitMode::Appear
            } else {
                crate::wait::WaitMode::Gone
            };
            let curtain = Arc::clone(&self.privacy_curtain);
            return crate::wait::wait_for_text(
                method,
                text,
                mode,
                *timeout_ms,
                || self.observe_receipt(device_id, "phone.observe"),
                || curtain.snapshot(device_id),
            )
            .await;
        }

        // Mutating commands below: enforce every safety fence fail-closed.
        let is_fill_secret = matches!(command, PhoneCommand::FillSecret { .. });
        let curtain_before = self.privacy_curtain.snapshot(device_id);
        if curtain_before.active {
            return refused(
                None,
                "privacy_curtain_active",
                json!({ "method": method, "reason": "privacy curtain is active" }),
            );
        }

        self.settle_release_before_input(device_id).await;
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
            if session.taint.is_tainted() || session.release.is_owed() {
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
        if let PhoneCommand::OpenApp { bundle_id } = &command
            && !crate::guards::is_exact_bundle_id(bundle_id)
        {
            return refused(
                active_snapshot,
                "invalid_argument",
                json!({ "method": method, "reason": crate::guards::BUNDLE_ID_REQUIRED }),
            );
        }

        if is_fill_secret {
            let PhoneCommand::FillSecret {
                handle,
                mode,
                snapshot_id,
                ref_id,
            } = command
            else {
                unreachable!()
            };
            return self
                .execute_fill_secret(
                    device_id,
                    method,
                    driver,
                    platform,
                    last_obs,
                    active_epoch,
                    call_id,
                    active_snapshot,
                    curtain_before,
                    handle,
                    mode,
                    snapshot_id,
                    ref_id,
                    secret_override,
                )
                .await;
        }

        // Fresh live foreground/security probe (non-mutating peek) so app switches or secure
        // surfaces appearing after the last observe() never slip past in-process dispatch.
        let live_obs = match driver.peek_observation(device_id).await {
            Ok(obs) => obs,
            Err(err) => return screen_unknown(active_snapshot, method, &err),
        };
        if live_obs.secure_screen_detected {
            let code = match command {
                PhoneCommand::Tap { .. }
                | PhoneCommand::Fill { .. }
                | PhoneCommand::Swipe { .. }
                | PhoneCommand::Pinch { .. }
                | PhoneCommand::Rotate { .. } => "secure_screen_active",
                _ => "secure_screen_detected",
            };
            return refused(
                active_snapshot,
                code,
                json!({ "method": method, "code": code }),
            );
        }
        let Some(live_fg) = live_obs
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
        if let PhoneCommand::OpenApp { bundle_id } = &command
            && let Some(denial) = self.evaluate_live_bundle_policy(
                device_id,
                platform,
                bundle_id,
                method,
                None,
                active_snapshot.clone(),
            )
        {
            return denial;
        }
        if let Some(denial) = self.evaluate_live_bundle_policy(
            device_id,
            platform,
            live_fg,
            method,
            None,
            active_snapshot.clone(),
        ) {
            return denial;
        }
        if !matches!(command, PhoneCommand::OpenApp { .. })
            && let Some(prev_fg) = last_obs
                .as_ref()
                .and_then(|o| o.foreground_bundle.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            && !prev_fg.eq_ignore_ascii_case(live_fg)
        {
            return refused(
                active_snapshot,
                "foreground_changed",
                json!({
                    "method": method,
                    "code": "foreground_changed",
                    "expectedForegroundBundle": prev_fg,
                    "actualForegroundBundle": live_fg,
                }),
            );
        }

        let is_ref_bound = matches!(
            command,
            PhoneCommand::Tap { .. } | PhoneCommand::Fill { .. }
        );
        let (driver_cmd, detail) = match command {
            PhoneCommand::Tap {
                ref_id,
                snapshot_id,
            } => {
                let (el_ref, el) =
                    match resolve_element(last_obs.as_ref(), &ref_id, snapshot_id.as_ref()) {
                        Ok(pair) => pair,
                        Err(code) => {
                            return refused(active_snapshot, code, json!({ "method": method }));
                        }
                    };
                let live_secure = live_obs
                    .elements
                    .iter()
                    .any(|e| e.element_ref.ref_id == el_ref.ref_id && e.is_secure);
                if el.is_secure || live_secure {
                    return refused(
                        active_snapshot,
                        "policy_denied",
                        json!({
                            "method": method,
                            "refId": el_ref.ref_id,
                            "code": "secure_element_blocked",
                            "reason": "target is a secure element; use phone.fillSecret() or ask the person to handle it",
                        }),
                    );
                }
                let detail = json!({
                    "method": method,
                    "refId": el_ref.ref_id,
                    "snapshotId": el_ref.snapshot_id,
                });
                (DriverCommand::Tap { target: el_ref }, detail)
            }
            PhoneCommand::Fill {
                ref_id,
                text,
                snapshot_id,
            } => {
                let (el_ref, el) =
                    match resolve_element(last_obs.as_ref(), &ref_id, snapshot_id.as_ref()) {
                        Ok(pair) => pair,
                        Err(code) => {
                            return refused(active_snapshot, code, json!({ "method": method }));
                        }
                    };
                let live_secure = live_obs
                    .elements
                    .iter()
                    .any(|e| e.element_ref.ref_id == el_ref.ref_id && e.is_secure);
                if el.is_secure || live_secure {
                    return refused(
                        active_snapshot,
                        "policy_denied",
                        json!({
                            "method": method,
                            "refId": el_ref.ref_id,
                            "code": "secure_field_requires_fill_secret",
                            "reason": "target is a secure field; use phone.fillSecret() instead of phone.type()",
                        }),
                    );
                }
                let detail = json!({
                    "method": method,
                    "refId": el_ref.ref_id,
                    "snapshotId": el_ref.snapshot_id,
                    "textLength": text.chars().count(),
                });
                (
                    DriverCommand::FillText {
                        target: el_ref,
                        text,
                    },
                    detail,
                )
            }
            PhoneCommand::Swipe {
                start_x,
                start_y,
                end_x,
                end_y,
                duration_ms,
                motion,
                edge,
            } => {
                if let Some(obs) = last_obs.as_ref()
                    && obs.secure_screen_detected
                {
                    return refused(
                        active_snapshot,
                        "secure_screen_active",
                        json!({ "method": method }),
                    );
                }
                let hits_secure = |obs: &Observation| {
                    obs.elements.iter().any(|el| {
                        el.is_secure
                            && crate::swipe::segment_intersects_box(
                                f64::from(start_x),
                                f64::from(start_y),
                                f64::from(end_x),
                                f64::from(end_y),
                                &el.bounds,
                            )
                    })
                };
                if hits_secure(&live_obs) || last_obs.as_ref().is_some_and(hits_secure) {
                    return refused(
                        active_snapshot,
                        "policy_denied",
                        json!({
                            "method": method,
                            "code": "secure_element_blocked",
                            "reason": "swipe trajectory intersects a secure element; blocked",
                        }),
                    );
                }
                let detail = json!({
                    "method": method,
                    "startX": start_x,
                    "startY": start_y,
                    "endX": end_x,
                    "endY": end_y,
                    "durationMs": duration_ms,
                    "motion": motion,
                    "edge": edge,
                });
                (
                    DriverCommand::Swipe {
                        start_x,
                        start_y,
                        end_x,
                        end_y,
                        duration_ms,
                        motion,
                        edge,
                    },
                    detail,
                )
            }
            PhoneCommand::Pinch {
                center_x,
                center_y,
                scale,
                span_pt,
                duration_ms,
            } => {
                if !center_x.is_finite()
                    || !center_y.is_finite()
                    || !scale.is_finite()
                    || scale <= 0.0
                    || span_pt.is_some_and(|v| !v.is_finite() || v <= 0.0)
                {
                    return refused(
                        active_snapshot,
                        "invalid_argument",
                        json!({ "method": method, "reason": "pinch parameters must be finite and positive" }),
                    );
                }
                let viewport = live_obs
                    .viewport_width
                    .zip(live_obs.viewport_height)
                    .or_else(|| {
                        last_obs
                            .as_ref()
                            .and_then(|o| o.viewport_width.zip(o.viewport_height))
                    });
                let Some(pinch_segs) = crate::adapter::pinch_finger_segments(
                    center_x, center_y, scale, span_pt, viewport,
                ) else {
                    return refused(
                        active_snapshot,
                        "invalid_argument",
                        json!({ "method": method, "reason": "pinch finger coordinates must stay finite" }),
                    );
                };
                let hits_secure = |obs: &Observation| {
                    point_hits_secure_element(obs, center_x, center_y)
                        || pinch_segs.iter().any(|&((sx, sy), (ex, ey))| {
                            obs.elements.iter().any(|e| {
                                (e.is_secure
                                    || crate::cover::is_secure_role(&crate::cover::norm(&e.role)))
                                    && crate::swipe::segment_intersects_box(
                                        sx, sy, ex, ey, &e.bounds,
                                    )
                            })
                        })
                };
                if hits_secure(&live_obs)
                    || last_obs
                        .as_ref()
                        .is_some_and(|obs| obs.secure_screen_detected || hits_secure(obs))
                {
                    return refused(
                        active_snapshot,
                        "policy_denied",
                        json!({
                            "method": method,
                            "code": "secure_element_blocked",
                            "reason": "gesture intersects a secure element or secure screen; blocked",
                        }),
                    );
                }
                let detail = json!({
                    "method": method,
                    "centerX": center_x,
                    "centerY": center_y,
                    "scale": scale,
                    "spanPt": span_pt,
                    "durationMs": duration_ms,
                });
                (
                    DriverCommand::Pinch {
                        center_x,
                        center_y,
                        scale,
                        span_pt,
                        duration_ms,
                    },
                    detail,
                )
            }
            PhoneCommand::Rotate {
                center_x,
                center_y,
                angle_radians,
                radius_pt,
                duration_ms,
            } => {
                if !center_x.is_finite()
                    || !center_y.is_finite()
                    || !angle_radians.is_finite()
                    || radius_pt.is_some_and(|v| !v.is_finite() || v <= 0.0)
                {
                    return refused(
                        active_snapshot,
                        "invalid_argument",
                        json!({ "method": method, "reason": "rotate parameters must be finite" }),
                    );
                }
                let viewport = live_obs
                    .viewport_width
                    .zip(live_obs.viewport_height)
                    .or_else(|| {
                        last_obs
                            .as_ref()
                            .and_then(|o| o.viewport_width.zip(o.viewport_height))
                    });
                let Some(rotate_segs) = crate::adapter::rotate_finger_segments(
                    center_x,
                    center_y,
                    angle_radians,
                    radius_pt,
                    viewport,
                ) else {
                    return refused(
                        active_snapshot,
                        "invalid_argument",
                        json!({ "method": method, "reason": "rotate finger coordinates must stay finite" }),
                    );
                };
                let hits_secure = |obs: &Observation| {
                    point_hits_secure_element(obs, center_x, center_y)
                        || rotate_segs.iter().any(|&((sx, sy), (ex, ey))| {
                            obs.elements.iter().any(|e| {
                                (e.is_secure
                                    || crate::cover::is_secure_role(&crate::cover::norm(&e.role)))
                                    && crate::swipe::segment_intersects_box(
                                        sx, sy, ex, ey, &e.bounds,
                                    )
                            })
                        })
                };
                if hits_secure(&live_obs)
                    || last_obs
                        .as_ref()
                        .is_some_and(|obs| obs.secure_screen_detected || hits_secure(obs))
                {
                    return refused(
                        active_snapshot,
                        "policy_denied",
                        json!({
                            "method": method,
                            "code": "secure_element_blocked",
                            "reason": "gesture intersects a secure element or secure screen; blocked",
                        }),
                    );
                }
                let detail = json!({
                    "method": method,
                    "centerX": center_x,
                    "centerY": center_y,
                    "angleRadians": angle_radians,
                    "radiusPt": radius_pt,
                    "durationMs": duration_ms,
                });
                (
                    DriverCommand::Rotate {
                        center_x,
                        center_y,
                        angle_radians,
                        radius_pt,
                        duration_ms,
                    },
                    detail,
                )
            }
            PhoneCommand::ScrollUntilVisible { options } => {
                if let Err(err) = options.validate() {
                    return refused(
                        active_snapshot,
                        error_code_for(&err),
                        json!({ "method": method, "reason": err.to_string() }),
                    );
                }
                if let Some(obs) = last_obs.as_ref()
                    && obs.secure_screen_detected
                {
                    return refused(
                        active_snapshot,
                        "secure_screen_detected",
                        json!({ "method": method }),
                    );
                }
                let detail = json!({
                    "method": method,
                    "direction": options.direction,
                    "maxSwipes": options.max_swipes,
                    "found": true,
                });
                (DriverCommand::ScrollUntilVisible { options }, detail)
            }
            PhoneCommand::PressKey { key } => {
                if live_obs.has_password_field || has_secure_field(&live_obs) {
                    return refused(
                        active_snapshot,
                        "policy_denied",
                        json!({
                            "method": method,
                            "code": "secure_field_requires_fill_secret",
                            "reason": "secure password field active; use phone.fillSecret() instead of phone.pressKey()",
                        }),
                    );
                }
                let detail = json!({ "method": method, "key": key });
                (DriverCommand::PressKey { key }, detail)
            }
            PhoneCommand::Button { button } => {
                let detail = json!({ "method": method, "button": button });
                (DriverCommand::PressButton { button }, detail)
            }
            PhoneCommand::OpenApp { bundle_id } => {
                let detail = json!({ "method": method, "bundleId": bundle_id });
                (DriverCommand::OpenApp { bundle_id }, detail)
            }
            _ => unreachable!("non-mutating commands handled above"),
        };

        // Final TOCTOU recheck immediately before dispatch across the async probe window.
        let expected_snap = if is_ref_bound {
            active_snapshot.as_ref()
        } else {
            None
        };
        if let Err(code) = self
            .recheck_pre_dispatch_fences(device_id, active_epoch, curtain_before, expected_snap)
            .await
        {
            return refused(active_snapshot, code, json!({ "method": method }));
        }

        let res = driver
            .send_command(device_id, driver_cmd, active_epoch)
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

    /// Evaluates both `sensitive_denylist` (`is_protected_app`) and `policy_guard` against a
    /// live foreground or target bundle, returning a fail-closed refusal receipt when denied.
    pub(super) fn evaluate_live_bundle_policy(
        &self,
        device_id: &str,
        platform: Platform,
        bundle: &str,
        method: &'static str,
        secret_handle: Option<crate::protocol::SecretHandle>,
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
            secret_handle,
        };
        match self.policy_guard.evaluate(&policy_ctx) {
            PolicyDecision::Allow | PolicyDecision::RequireSecret { .. } => None,
            PolicyDecision::Deny { code, reason } => {
                let err_code = if code == "hard_denied_app" {
                    "hard_denied_app"
                } else if code == "blocked_bundle" {
                    "blocked_bundle"
                } else {
                    "policy_denied"
                };
                Some(refused(
                    active_snapshot,
                    err_code,
                    json!({ "method": method, "code": code, "reason": reason }),
                ))
            }
            PolicyDecision::RequireHuman { reason, .. } => Some(refused(
                active_snapshot,
                "wait_auth_required",
                json!({ "method": method, "reason": reason }),
            )),
        }
    }

    /// Final pre-dispatch TOCTOU recheck after async probes: ensures privacy curtain did not
    /// activate or transition, emergency stop is clear, the control epoch is still valid (not
    /// paused/revoked/expired), the session is not tainted or waiting for auth, and any bound
    /// element snapshot is still current.
    pub(super) async fn recheck_pre_dispatch_fences(
        &self,
        device_id: &str,
        active_epoch: u64,
        curtain_before: crate::guards::CurtainSnapshot,
        expected_snapshot: Option<&SnapshotId>,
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
        if let Err(denied) = state.locks.validate_epoch_detailed(device_id, active_epoch) {
            return Err(denied.error_code());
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
        if let Some(expected) = expected_snapshot {
            match &session.last_observation {
                Some(latest) if &latest.snapshot_id == expected => {}
                _ => return Err("stale_snapshot"),
            }
        }
        Ok(())
    }

    pub async fn execute_batch(
        &self,
        target: impl Into<CommandTarget>,
        request: BatchActionRequest,
    ) -> BatchActionReceipt {
        let target = target.into().fenced(&self.privacy_curtain);
        crate::batch::run_batch_steps(request.steps, request.stop_on_failure, |step| {
            self.execute_one(target.clone(), step)
        })
        .await
    }
}

/// Whether a failed release was refused before anything reached the device.
pub(super) fn release_never_left(err: &PhoneError) -> bool {
    matches!(
        err,
        PhoneError::DeviceNotFound(_)
            | PhoneError::InvalidArgument(_)
            | PhoneError::Unimplemented(_)
            | PhoneError::ControlLocked(_)
            | PhoneError::StaleControlEpoch { .. }
            | PhoneError::PolicyDenied { .. }
            | PhoneError::Busy { .. }
    )
}
