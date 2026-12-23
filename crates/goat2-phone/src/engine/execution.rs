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
        let target = target.into();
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
            let driver = {
                let state = self.state.lock().await;
                let Some(session) = state.sessions.get(device_id) else {
                    return refused(None, "device_not_found", json!({ "method": method }));
                };
                Arc::clone(&session.driver)
            };
            return match driver.release_hid(device_id).await {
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
                Err(
                    err @ (PhoneError::DeviceNotFound(_)
                    | PhoneError::InvalidArgument(_)
                    | PhoneError::Unimplemented(_)
                    | PhoneError::ControlLocked(_)
                    | PhoneError::StaleControlEpoch { .. }
                    | PhoneError::PolicyDenied { .. }
                    | PhoneError::Busy { .. }),
                ) => refused(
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
        } = &command
        {
            let curtain = Arc::clone(&self.privacy_curtain);
            return crate::wait::wait_until_stable(
                method,
                *stable_ms,
                *timeout_ms,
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
        if self.privacy_curtain.is_active(device_id) {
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
            let Some(lock) = state.locks.get(device_id).cloned() else {
                return refused(None, "device_not_found", json!({ "method": method }));
            };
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
        let secret_handle = match &command {
            PhoneCommand::FillSecret { handle, .. } => Some(handle.clone()),
            _ => None,
        };
        if let PhoneCommand::OpenApp { bundle_id } = &command
            && !crate::guards::is_exact_bundle_id(bundle_id)
        {
            return refused(
                active_snapshot,
                "invalid_argument",
                json!({ "method": method, "reason": crate::guards::BUNDLE_ID_REQUIRED }),
            );
        }
        let policy_fg = match &command {
            PhoneCommand::OpenApp { bundle_id } => Some(bundle_id.clone()),
            _ => last_obs.as_ref().and_then(|o| o.foreground_bundle.clone()),
        };
        let policy_ctx = PolicyContext {
            device_id: device_id.to_owned(),
            platform,
            foreground_bundle: policy_fg,
            allow_control: true,
            method: method.to_owned(),
            is_mutating: true,
            secret_handle,
        };
        match self.policy_guard.evaluate(&policy_ctx) {
            PolicyDecision::Allow | PolicyDecision::RequireSecret { .. } => {}
            PolicyDecision::Deny { code, reason } => {
                let err_code = if code == "blocked_bundle" {
                    "blocked_bundle"
                } else {
                    "policy_denied"
                };
                return refused(
                    active_snapshot,
                    err_code,
                    json!({ "method": method, "code": code, "reason": reason }),
                );
            }
            PolicyDecision::RequireHuman { reason, .. } => {
                return refused(
                    active_snapshot,
                    "wait_auth_required",
                    json!({ "method": method, "reason": reason }),
                );
            }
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
                    handle,
                    mode,
                    snapshot_id,
                    ref_id,
                    secret_override,
                )
                .await;
        }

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
                if el.is_secure {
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
                if el.is_secure {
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
                if let Some(obs) = last_obs.as_ref() {
                    if obs.secure_screen_detected {
                        return refused(
                            active_snapshot,
                            "secure_screen_active",
                            json!({ "method": method }),
                        );
                    }
                    if obs.elements.iter().any(|el| {
                        el.is_secure
                            && crate::swipe::segment_intersects_box(
                                f64::from(start_x),
                                f64::from(start_y),
                                f64::from(end_x),
                                f64::from(end_y),
                                &el.bounds,
                            )
                    }) {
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
                if let Some(obs) = last_obs.as_ref()
                    && (obs.secure_screen_detected
                        || point_hits_secure_element(obs, center_x, center_y))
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
                if let Some(obs) = last_obs.as_ref()
                    && (obs.secure_screen_detected
                        || point_hits_secure_element(obs, center_x, center_y))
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

    pub async fn execute_batch(
        &self,
        target: impl Into<CommandTarget>,
        request: BatchActionRequest,
    ) -> BatchActionReceipt {
        let target = target.into();
        crate::batch::run_batch_steps(request.steps, request.stop_on_failure, |step| {
            self.execute_one(target.clone(), step)
        })
        .await
    }
}
