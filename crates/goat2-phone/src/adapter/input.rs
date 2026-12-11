//! Swipe and live-input handling.

use std::time::Duration;

use super::*;

/// Minimum interval between legacy mid-swipe background foreground probes when the sidecar
/// does not advertise `capabilities.foregroundBinding: true`.
const LEGACY_TOUCH_MOVE_PROBE_INTERVAL: Duration = Duration::from_secs(1);

/// RAII guard ensuring an in-flight multi-step `live_input` gesture never leaves a virtual
/// contact held down if the future returns early or is cancelled mid-swipe.
struct TouchCancelGuard {
    armed: bool,
    device_id: String,
    control_epoch: u64,
    contact_id: u8,
    expected_fg: Option<String>,
    use_sidecar: bool,
    sidecar: Arc<SidecarTransport>,
    engine: Arc<CommandEngine>,
    adapter_tainted: Arc<StdMutex<BTreeMap<String, Option<SnapshotId>>>>,
    taint_snapshot_id: Option<SnapshotId>,
}

impl TouchCancelGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TouchCancelGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(self.device_id.clone(), self.taint_snapshot_id.clone());
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let device_id = self.device_id.clone();
            let control_epoch = self.control_epoch;
            let contact_id = self.contact_id;
            let expected_fg = self.expected_fg.clone();
            let use_sidecar = self.use_sidecar;
            let sidecar = Arc::clone(&self.sidecar);
            let engine = Arc::clone(&self.engine);
            handle.spawn(async move {
                let cancel = LiveInputEvent::TouchCancel { contact_id };
                if use_sidecar {
                    let _ = sidecar
                        .live_input_with_foreground(
                            &device_id,
                            control_epoch,
                            &cancel,
                            expected_fg.as_deref(),
                        )
                        .await;
                } else {
                    let _ = engine
                        .dispatch_live_input(&device_id, control_epoch, cancel)
                        .await;
                }
            });
        }
    }
}

impl Goat2PhoneAdapter {
    fn check_cached_swipe_security(
        &self,
        device_id: &str,
        request: &SwipeRequest,
    ) -> Option<CommandReceipt> {
        let cached = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .cloned()?;
        if cached.secure_screen_detected || cached.locked == Some(true) {
            return Some(CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: cached.snapshot_id,
                error_code: Some("control_locked".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.swipe",
                    "reason": "secure screen or lockscreen active; swipe blocked",
                }),
            });
        }
        for (px, py) in [
            (request.start_x, request.start_y),
            (request.end_x, request.end_y),
        ] {
            if cached.secure_boxes.iter().any(|b| point_in_box(px, py, b)) {
                return Some(CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: cached.snapshot_id,
                    error_code: Some("policy_denied".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.swipe",
                        "reason": "swipe endpoint intersects a secure element; blocked",
                    }),
                });
            }
        }
        None
    }

    /// Executes a swipe with explicit 60Hz `sleep_until` kinematics (`SwipeMotion::Flick`
    /// or `SwipeMotion::Place`) and [`DigitizerEdge`] origin hints.
    pub async fn swipe_with_options(
        &self,
        target: impl Into<CommandTarget>,
        request: SwipeRequest,
    ) -> CommandReceipt {
        let target = target.into();
        if ![
            request.start_x,
            request.start_y,
            request.end_x,
            request.end_y,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("invalid_argument".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.swipe",
                    "reason": "swipe coordinates must be finite",
                }),
            };
        }

        if self.is_adapter_tainted(&target.device_id) {
            return CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("tainted_session".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.swipe",
                    "reason": "session is tainted; observe and clear_taint before swipe",
                }),
            };
        }
        if let Some(refusal) = self.sidecar_wait_auth_refusal(&target.device_id, "phone.swipe") {
            return refusal;
        }

        let duration_ms = request.duration_ms.clamp(60, 5_000);

        if request.edge != DigitizerEdge::None || request.motion != SwipeMotion::Flick {
            let use_sidecar = self.use_sidecar_for(&target.device_id).await;
            let sidecar_caps = if use_sidecar {
                self.sidecar_capabilities().await
            } else {
                SidecarCapabilities::default()
            };

            if use_sidecar && sidecar_caps.atomic_swipe_motion_edge {
                if self.privacy_curtain.is_active(&target.device_id) {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("privacy_curtain_active".to_owned()),
                        nothing_sent: true,
                        detail: json!({ "method": "phone.swipe" }),
                    };
                }
                if let Some(refusal) = self.check_cached_swipe_security(&target.device_id, &request)
                {
                    return refusal;
                }
                return self
                    .act(
                        target,
                        PhoneCommand::Swipe {
                            start_x: request.start_x.round() as i32,
                            start_y: request.start_y.round() as i32,
                            end_x: request.end_x.round() as i32,
                            end_y: request.end_y.round() as i32,
                            duration_ms,
                            motion: request.motion,
                            edge: request.edge,
                        },
                    )
                    .await;
            }

            let Some(lock) = self.lock_state(&target.device_id).await else {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("device_not_found".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.swipe",
                        "reason": "device lock state unavailable",
                    }),
                };
            };
            if lock.paused || !lock.allow_control {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some(if lock.paused {
                        "device_paused".to_owned()
                    } else {
                        "control_locked".to_owned()
                    }),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.swipe",
                        "controlEpoch": lock.control_epoch,
                    }),
                };
            }
            let active_epoch = match target.control_epoch {
                Some(expected) if expected != lock.control_epoch => {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("stale_control_epoch".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.swipe",
                            "expectedEpoch": expected,
                            "currentEpoch": lock.control_epoch,
                        }),
                    };
                }
                Some(expected) => expected,
                None => {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("control_locked".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.swipe",
                            "reason": "explicit controlEpoch is required for paced/edge swipe",
                        }),
                    };
                }
            };

            let verified_fg = if use_sidecar {
                match self
                    .verify_sidecar_mutation_foreground(&target, "phone.swipe", None)
                    .await
                {
                    Ok(fg) => fg,
                    Err(refusal) => return refusal,
                }
            } else {
                None
            };

            if let Some(refusal) = self.check_cached_swipe_security(&target.device_id, &request) {
                return refusal;
            }

            let start_instant = tokio::time::Instant::now();
            let mut cancel_guard = TouchCancelGuard {
                armed: true,
                device_id: target.device_id.clone(),
                control_epoch: active_epoch,
                contact_id: 1,
                expected_fg: verified_fg.clone(),
                use_sidecar,
                sidecar: Arc::clone(&self.sidecar),
                engine: Arc::clone(&self.engine),
                adapter_tainted: Arc::clone(&self.adapter_tainted),
                taint_snapshot_id: self.cached_snapshot_id(&target.device_id),
            };

            match self
                .send_live_input_bound(
                    &target.device_id,
                    active_epoch,
                    LiveInputEvent::TouchBegin {
                        contact_id: 1,
                        x: request.start_x,
                        y: request.start_y,
                        edge: request.edge,
                    },
                    verified_fg.as_deref(),
                    true,
                )
                .await
            {
                Ok(ActionEffect::Done) => {}
                Ok(ActionEffect::NotSent) => {
                    cancel_guard.disarm();
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("swipe_not_sent".to_owned()),
                        nothing_sent: true,
                        detail: json!({ "method": "phone.swipe" }),
                    };
                }
                Ok(ActionEffect::Unknown) => {
                    self.mark_adapter_tainted(&target.device_id);
                    cancel_guard.disarm();
                    return CommandReceipt {
                        verdict: CommandVerdict::Unverifiable,
                        effect: ActionEffect::Unknown,
                        snapshot_id: None,
                        error_code: Some("swipe_effect_unknown".to_owned()),
                        nothing_sent: false,
                        detail: json!({ "method": "phone.swipe" }),
                    };
                }
                Err(PhoneError::Unimplemented(_)) => {
                    cancel_guard.disarm();
                    return self
                        .act(
                            target,
                            PhoneCommand::Swipe {
                                start_x: request.start_x.round() as i32,
                                start_y: request.start_y.round() as i32,
                                end_x: request.end_x.round() as i32,
                                end_y: request.end_y.round() as i32,
                                duration_ms,
                                motion: request.motion,
                                edge: request.edge,
                            },
                        )
                        .await;
                }
                Err(PhoneError::Transport(reason)) => {
                    self.mark_adapter_tainted(&target.device_id);
                    cancel_guard.disarm();
                    return CommandReceipt {
                        verdict: CommandVerdict::Unverifiable,
                        effect: ActionEffect::Unknown,
                        snapshot_id: None,
                        error_code: Some("transport_error".to_owned()),
                        nothing_sent: false,
                        detail: json!({
                            "method": "phone.swipe",
                            "reason": reason,
                        }),
                    };
                }
                Err(err) => {
                    cancel_guard.disarm();
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some(swipe_error_code(&err).to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.swipe",
                            "reason": err.to_string(),
                        }),
                    };
                }
            }

            let move_events = build_paced_swipe_events(&request, duration_ms);
            let mut last_legacy_move_probe: Option<tokio::time::Instant> = None;

            for (due, event) in move_events {
                tokio::time::sleep_until(start_instant + due).await;
                let is_touch_move = matches!(event, LiveInputEvent::TouchMove { .. });
                let skip_probe = if is_touch_move && use_sidecar {
                    if sidecar_caps.foreground_binding {
                        true
                    } else {
                        last_legacy_move_probe
                            .is_some_and(|last| last.elapsed() < LEGACY_TOUCH_MOVE_PROBE_INTERVAL)
                    }
                } else {
                    false
                };
                match self
                    .send_live_input_bound(
                        &target.device_id,
                        active_epoch,
                        event,
                        verified_fg.as_deref(),
                        skip_probe,
                    )
                    .await
                {
                    Ok(ActionEffect::Done) => {
                        if is_touch_move
                            && use_sidecar
                            && !sidecar_caps.foreground_binding
                            && !skip_probe
                        {
                            last_legacy_move_probe = Some(tokio::time::Instant::now());
                        }
                    }
                    other => {
                        let _ = self
                            .send_live_input_bound(
                                &target.device_id,
                                active_epoch,
                                LiveInputEvent::TouchCancel { contact_id: 1 },
                                verified_fg.as_deref(),
                                true,
                            )
                            .await;
                        self.mark_adapter_tainted(&target.device_id);
                        cancel_guard.disarm();
                        let reason = match other {
                            Ok(ActionEffect::Unknown) => {
                                "wire outcome unknown mid-swipe; touch cancelled".to_owned()
                            }
                            Ok(ActionEffect::NotSent) => {
                                "mid-swipe step refused after touch began; touch cancelled"
                                    .to_owned()
                            }
                            Ok(ActionEffect::Done) => unreachable!(),
                            Err(err) => err.to_string(),
                        };
                        return CommandReceipt {
                            verdict: CommandVerdict::Unverifiable,
                            effect: ActionEffect::Unknown,
                            snapshot_id: None,
                            error_code: Some("swipe_effect_unknown".to_owned()),
                            nothing_sent: false,
                            detail: json!({
                                "method": "phone.swipe",
                                "reason": reason,
                            }),
                        };
                    }
                }
            }

            cancel_guard.disarm();
            return CommandReceipt {
                verdict: CommandVerdict::Confirmed,
                effect: ActionEffect::Done,
                snapshot_id: None,
                error_code: None,
                nothing_sent: false,
                detail: json!({
                    "method": "phone.swipe",
                    "motion": request.motion,
                    "edge": request.edge,
                    "durationMs": duration_ms,
                }),
            };
        }

        self.act(
            target,
            PhoneCommand::Swipe {
                start_x: request.start_x.round() as i32,
                start_y: request.start_y.round() as i32,
                end_x: request.end_x.round() as i32,
                end_y: request.end_y.round() as i32,
                duration_ms,
                motion: SwipeMotion::Flick,
                edge: DigitizerEdge::None,
            },
        )
        .await
    }

    /// Dispatches a low-latency 60Hz interactive live input event enforcing `control_epoch`,
    /// [`PrivacyCurtainGate`], [`PolicyGuard`], taint, and Tier-A foreground binding.
    pub async fn send_live_input(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
    ) -> Result<ActionEffect, PhoneError> {
        self.send_live_input_bound(device_id, control_epoch, event, None, false)
            .await
    }

    async fn send_live_input_bound(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
        preverified_fg: Option<&str>,
        skip_probe_if_preverified: bool,
    ) -> Result<ActionEffect, PhoneError> {
        if self.is_adapter_tainted(device_id) {
            return Err(PhoneError::TaintedSession {
                call_id: 0,
                reason: "session is tainted; observe and clear_taint before live input".to_owned(),
            });
        }
        if self.use_sidecar_for(device_id).await {
            let lifts_touch = matches!(
                event,
                LiveInputEvent::TouchEnd { .. } | LiveInputEvent::TouchCancel { .. }
            );
            if !lifts_touch && self.sidecar_wait_auth_challenge(device_id).is_some() {
                return Err(PhoneError::ControlLocked(
                    "human authentication handoff is pending".to_owned(),
                ));
            }
            if self.privacy_curtain.is_active(device_id) {
                return Err(PhoneError::ControlLocked(
                    "privacy curtain active; live input blocked".to_owned(),
                ));
            }
            let expected_fg = if lifts_touch {
                preverified_fg
                    .map(str::to_owned)
                    .or_else(|| self.last_foreground_bundle(device_id))
            } else if skip_probe_if_preverified && let Some(fg) = preverified_fg {
                Some(fg.to_owned())
            } else if matches!(event, LiveInputEvent::TouchMove { .. })
                && let Some(fg) = preverified_fg
                && self.sidecar_supports_foreground_binding().await
            {
                // Sidecar enforces `expectedForegroundBundle` atomically on-device per TouchMove.
                Some(fg.to_owned())
            } else {
                let target = CommandTarget::with_epoch(device_id, control_epoch);
                let fresh = self
                    .verify_sidecar_mutation_foreground(&target, "phone.live_input", None)
                    .await
                    .map_err(|refusal| {
                        let code = refusal.error_code.as_deref().unwrap_or("policy_denied");
                        let reason = refusal
                            .detail
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("live input refused by Tier-A foreground guard");
                        PhoneError::PolicyDenied {
                            code: code.to_owned(),
                            reason: reason.to_owned(),
                        }
                    })?;
                if let (Some(expected), Some(actual)) = (preverified_fg, fresh.as_deref())
                    && !expected.eq_ignore_ascii_case(actual)
                {
                    return Err(PhoneError::PolicyDenied {
                        code: "foreground_changed".to_owned(),
                        reason: "foreground app changed during gesture".to_owned(),
                    });
                }
                fresh
            };
            return self
                .sidecar
                .live_input_with_foreground(
                    device_id,
                    control_epoch,
                    &event,
                    expected_fg.as_deref(),
                )
                .await;
        }
        self.engine
            .dispatch_live_input(device_id, control_epoch, event)
            .await
    }

    /// Returns a handle to the shared [`PrivacyCurtainGate`].
    pub fn privacy_curtain(&self) -> Arc<PrivacyCurtainGate> {
        Arc::clone(&self.privacy_curtain)
    }

    /// Returns a reference to the sidecar-backed physical iOS compatibility handle.
    pub fn physical_ios_driver(&self) -> &PhysicalIosSidecarHandle {
        &self.ios_handle
    }

    /// Returns a reference to the underlying [`SidecarTransport`].
    pub fn sidecar_transport(&self) -> &Arc<SidecarTransport> {
        &self.sidecar
    }

    /// Returns a reference to the wrapped local [`CommandEngine`].
    pub fn command_engine(&self) -> &Arc<CommandEngine> {
        &self.engine
    }
}
