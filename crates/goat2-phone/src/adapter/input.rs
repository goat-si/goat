//! Swipe and live-input handling.

use super::*;

struct LiveInputOpts<'a> {
    /// What the event belongs to, with the pauses it was given under.
    target: &'a CommandTarget,
    preverified_fg: Option<&'a str>,
    preverified_peer: Option<UdsPeerIdentity>,
    skip_probe_if_preverified: bool,
    move_segment: Option<(f64, f64, f64, f64)>,
}

impl<'a> LiveInputOpts<'a> {
    fn unverified(target: &'a CommandTarget) -> Self {
        Self {
            target,
            preverified_fg: None,
            preverified_peer: None,
            skip_probe_if_preverified: false,
            move_segment: None,
        }
    }
}

/// RAII guard ensuring an in-flight multi-step `live_input` gesture never leaves a virtual
/// contact held down if the future returns early or is cancelled mid-swipe.
///
/// On drop while armed, captures the live observation generation and snapshot ID at drop time,
/// spawns a `TouchCancel` cleanup RPC tracked via [`PendingContactRelease`], and taints the
/// session synchronously so recovery (`clear_taint`) serializes behind confirmed release and a
/// strictly post-release observation.
struct TouchCancelGuard {
    armed: bool,
    device_id: String,
    control_epoch: u64,
    contact_id: u8,
    expected_fg: Option<String>,
    expected_peer: Option<UdsPeerIdentity>,
    use_sidecar: bool,
    sidecar: Arc<SidecarTransport>,
    engine: Arc<CommandEngine>,
    adapter_tainted: Arc<StdMutex<BTreeMap<String, AdapterTaint>>>,
    taint_seq: Arc<AtomicU64>,
    last_observed: Arc<StdMutex<BTreeMap<String, CachedObservationGuard>>>,
    obs_seq: Arc<AtomicU64>,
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
        let taint_id = self.taint_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let tainted_at_gen = self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let snapshot_id = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&self.device_id)
            .and_then(|o| o.snapshot_id.clone());
        let (tx, rx) = tokio::sync::watch::channel::<Option<Result<u64, ()>>>(None);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let device_id = self.device_id.clone();
            let control_epoch = self.control_epoch;
            let contact_id = self.contact_id;
            let expected_fg = self.expected_fg.clone();
            let expected_peer = self.expected_peer;
            let use_sidecar = self.use_sidecar;
            let sidecar = Arc::clone(&self.sidecar);
            let engine = Arc::clone(&self.engine);
            let obs_seq = Arc::clone(&self.obs_seq);
            handle.spawn(async move {
                let cancel = LiveInputEvent::TouchCancel { contact_id };
                let res = if use_sidecar {
                    sidecar
                        .live_input_with_foreground_bound(
                            &device_id,
                            control_epoch,
                            &cancel,
                            expected_fg.as_deref(),
                            expected_peer,
                        )
                        .await
                } else {
                    engine
                        .dispatch_live_input(&device_id, control_epoch, cancel)
                        .await
                };
                if res == Ok(ActionEffect::Done) {
                    let released_gen = obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
                    let _ = tx.send(Some(Ok(released_gen)));
                } else {
                    let _ = tx.send(Some(Err(())));
                }
            });
        } else {
            let _ = tx.send(Some(Err(())));
        }
        let mut tainted = self
            .adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (mut pending_releases, merged_gen) = match tainted.remove(&self.device_id) {
            Some(prev) => (
                prev.pending_releases,
                prev.tainted_at_gen.max(tainted_at_gen),
            ),
            None => (Vec::new(), tainted_at_gen),
        };
        pending_releases.push(PendingContactRelease {
            status: rx,
            control_epoch: self.control_epoch,
            contact_id: self.contact_id,
            expected_fg: self.expected_fg.clone(),
            expected_peer: self.expected_peer,
            use_sidecar: self.use_sidecar,
        });
        tainted.insert(
            self.device_id.clone(),
            AdapterTaint {
                taint_id,
                tainted_at_gen: merged_gen,
                snapshot_id,
                pending_releases,
            },
        );
    }
}

impl Goat2PhoneAdapter {
    pub(super) fn check_cached_swipe_security_coords(
        &self,
        device_id: &str,
        start_x: f64,
        start_y: f64,
        end_x: f64,
        end_y: f64,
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
        if cached
            .secure_boxes
            .iter()
            .any(|b| segment_intersects_box(start_x, start_y, end_x, end_y, b))
        {
            return Some(CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: cached.snapshot_id,
                error_code: Some("policy_denied".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.swipe",
                    "code": "secure_element_blocked",
                    "reason": "swipe trajectory intersects a secure element; blocked",
                }),
            });
        }
        None
    }

    fn check_cached_swipe_security(
        &self,
        device_id: &str,
        request: &SwipeRequest,
    ) -> Option<CommandReceipt> {
        self.check_cached_swipe_security_coords(
            device_id,
            request.start_x,
            request.start_y,
            request.end_x,
            request.end_y,
        )
    }

    async fn confirm_touch_cancel_and_taint(
        &self,
        device_id: &str,
        control_epoch: u64,
        contact_id: u8,
        expected_fg: Option<&str>,
        expected_peer: Option<UdsPeerIdentity>,
        use_sidecar: bool,
    ) {
        // Install pending-release taint synchronously BEFORE awaiting TouchCancel so no
        // concurrent caller can enter an input path while contact release is in flight.
        let (tx, rx) = tokio::sync::watch::channel::<Option<Result<u64, ()>>>(None);
        let taint_id = self.mark_adapter_tainted_with_release(
            device_id,
            Some(PendingContactRelease {
                status: rx,
                control_epoch,
                contact_id,
                expected_fg: expected_fg.map(str::to_owned),
                expected_peer,
                use_sidecar,
            }),
        );
        let cancel = LiveInputEvent::TouchCancel { contact_id };
        let res = if use_sidecar {
            self.sidecar
                .live_input_with_foreground_bound(
                    device_id,
                    control_epoch,
                    &cancel,
                    expected_fg,
                    expected_peer,
                )
                .await
        } else {
            self.engine
                .dispatch_live_input(device_id, control_epoch, cancel)
                .await
        };
        if res == Ok(ActionEffect::Done) {
            let released_gen = self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = tx.send(Some(Ok(released_gen)));
            if let Some(stored) = self
                .adapter_tainted
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(device_id)
                && stored.taint_id == taint_id
            {
                stored.tainted_at_gen = stored.tainted_at_gen.max(released_gen);
                if stored.pending_releases.len() == 1 {
                    stored.pending_releases.clear();
                } else {
                    // Retain any earlier unconfirmed releases; remove only the release we just pushed.
                    let _ = stored.pending_releases.pop();
                }
            }
        } else {
            let _ = tx.send(Some(Err(())));
        }
    }

    /// Executes a swipe with explicit 60Hz `sleep_until` kinematics (`SwipeMotion::Flick`
    /// or `SwipeMotion::Place`) and [`DigitizerEdge`] origin hints.
    pub async fn swipe_with_options(
        &self,
        target: impl Into<CommandTarget>,
        request: SwipeRequest,
    ) -> CommandReceipt {
        let target = target.into().fenced(&self.privacy_curtain);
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

        let dev_lock = self.device_recovery_lock(&target.device_id);
        let _recovery_guard = dev_lock.lock().await;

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
        let use_sidecar = self.use_sidecar_for(&target.device_id).await;
        if use_sidecar && self.privacy_curtain.is_active(&target.device_id) {
            return CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("privacy_curtain_active".to_owned()),
                nothing_sent: true,
                detail: json!({ "method": "phone.swipe" }),
            };
        }

        if request.edge != DigitizerEdge::None || request.motion != SwipeMotion::Flick {
            let sidecar_caps = if use_sidecar {
                self.sidecar_capabilities().await
            } else {
                SidecarCapabilities::default()
            };

            if use_sidecar && sidecar_caps.atomic_swipe_motion_edge {
                // act_with_locked screens the trajectory after its foreground probe refreshed the
                // secure boxes; screening the cache here first would refuse on boxes the probe has
                // not had a chance to clear.
                return self
                    .act_with_locked(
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
                        None,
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

            let verified = if use_sidecar {
                match self
                    .verify_sidecar_mutation_foreground(&target, "phone.swipe", None, true)
                    .await
                {
                    Ok(fg) => Some(fg),
                    Err(refusal) => return refusal,
                }
            } else {
                None
            };
            let verified_fg = verified.as_ref().and_then(|v| v.bundle.clone());
            let verified_peer = verified.as_ref().and_then(|v| v.expected_peer);

            if let Some(refusal) = self.check_cached_swipe_security(&target.device_id, &request) {
                return refusal;
            }
            if !crate::input_budget::has_input_budget() {
                return crate::input_budget::deadline_exceeded_receipt("phone.swipe");
            }

            let start_instant = tokio::time::Instant::now();
            let mut cancel_guard = TouchCancelGuard {
                armed: true,
                device_id: target.device_id.clone(),
                control_epoch: active_epoch,
                contact_id: 1,
                expected_fg: verified_fg.clone(),
                expected_peer: verified_peer,
                use_sidecar,
                sidecar: Arc::clone(&self.sidecar),
                engine: Arc::clone(&self.engine),
                adapter_tainted: Arc::clone(&self.adapter_tainted),
                taint_seq: Arc::clone(&self.taint_seq),
                last_observed: Arc::clone(&self.last_observed),
                obs_seq: Arc::clone(&self.obs_seq),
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
                    LiveInputOpts {
                        preverified_fg: verified_fg.as_deref(),
                        preverified_peer: verified_peer,
                        skip_probe_if_preverified: true,
                        ..LiveInputOpts::unverified(&target)
                    },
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
                    self.confirm_touch_cancel_and_taint(
                        &target.device_id,
                        active_epoch,
                        1,
                        verified_fg.as_deref(),
                        verified_peer,
                        use_sidecar,
                    )
                    .await;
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
                Err(PhoneError::Unimplemented(reason)) => {
                    cancel_guard.disarm();
                    if use_sidecar && !sidecar_caps.atomic_swipe_motion_edge {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("unimplemented".to_owned()),
                            nothing_sent: true,
                            detail: json!({
                                "method": "phone.swipe",
                                "reason": format!("sidecar supports neither live_input nor atomicSwipeMotionEdge: {reason}"),
                            }),
                        };
                    }
                    return self
                        .act_with_locked(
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
                            None,
                        )
                        .await;
                }
                Err(PhoneError::Transport(reason)) => {
                    self.confirm_touch_cancel_and_taint(
                        &target.device_id,
                        active_epoch,
                        1,
                        verified_fg.as_deref(),
                        verified_peer,
                        use_sidecar,
                    )
                    .await;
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
            let mut prev_pos = (request.start_x, request.start_y);

            for (due, event) in move_events {
                tokio::time::sleep_until(start_instant + due).await;
                let move_segment = match &event {
                    LiveInputEvent::TouchMove { x, y, .. } => {
                        Some((prev_pos.0, prev_pos.1, *x, *y))
                    }
                    _ => None,
                };
                match self
                    .send_live_input_bound(
                        &target.device_id,
                        active_epoch,
                        event,
                        LiveInputOpts {
                            preverified_fg: verified_fg.as_deref(),
                            preverified_peer: verified_peer,
                            move_segment,
                            ..LiveInputOpts::unverified(&target)
                        },
                    )
                    .await
                {
                    Ok(ActionEffect::Done) => {
                        if let Some((_, _, nx, ny)) = move_segment {
                            prev_pos = (nx, ny);
                        }
                    }
                    other => {
                        self.confirm_touch_cancel_and_taint(
                            &target.device_id,
                            active_epoch,
                            1,
                            verified_fg.as_deref(),
                            verified_peer,
                            use_sidecar,
                        )
                        .await;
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

        // Sidecar swipes are screened inside act_with_locked after the foreground probe refreshed
        // the secure boxes (or against the caller's observation on the fast path); screening the
        // cache here first would refuse on boxes that probe is about to clear.
        if !use_sidecar
            && let Some(refusal) = self.check_cached_swipe_security(&target.device_id, &request)
        {
            return refusal;
        }

        self.act_with_locked(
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
            None,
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
        self.send_live_input_to(device_id, control_epoch, event, None)
            .await
    }

    /// Types `text` where the focus is, refused with `foreground_changed` unless `app` is in front.
    pub async fn send_text_to_app(
        &self,
        device_id: &str,
        control_epoch: u64,
        text: &str,
        app: &str,
    ) -> Result<ActionEffect, PhoneError> {
        let event = LiveInputEvent::Text {
            text: text.to_owned(),
        };
        self.send_live_input_to(device_id, control_epoch, event, Some(app))
            .await
    }

    async fn send_live_input_to(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
        app: Option<&str>,
    ) -> Result<ActionEffect, PhoneError> {
        let target =
            CommandTarget::with_epoch(device_id, control_epoch).fenced(&self.privacy_curtain);
        let dev_lock = self.device_recovery_lock(device_id);
        let _recovery_guard = dev_lock.lock().await;
        // Even the first event may have landed before the reply was lost. Record
        // that uncertainty before releasing the device lock to the next action.
        let result = self
            .send_live_input_locked(&target, control_epoch, event, app)
            .await;
        if !matches!(result, Ok(ActionEffect::NotSent)) {
            self.mark_mutated_since_observe(device_id);
        }
        if matches!(result, Err(PhoneError::Transport(_))) {
            self.mark_adapter_tainted(device_id);
        }
        result
    }

    async fn send_live_input_locked(
        &self,
        target: &CommandTarget,
        control_epoch: u64,
        event: LiveInputEvent,
        app: Option<&str>,
    ) -> Result<ActionEffect, PhoneError> {
        let device_id = target.device_id.as_str();
        let opts = || LiveInputOpts {
            preverified_fg: app,
            ..LiveInputOpts::unverified(target)
        };
        if let LiveInputEvent::Text { ref text } = event
            && crate::chunked_typing::needs_chunked_typing(
                text,
                crate::chunked_typing::MAX_UTF16_CHUNK_UNITS,
            )
        {
            struct ChunkedCancelTaintGuard<'a> {
                adapter: &'a Goat2PhoneAdapter,
                device_id: &'a str,
                armed: bool,
            }
            impl Drop for ChunkedCancelTaintGuard<'_> {
                fn drop(&mut self) {
                    if self.armed {
                        self.adapter.mark_adapter_tainted(self.device_id);
                    }
                }
            }

            let chunks: Vec<String> = crate::chunked_typing::split_utf16_chunks(
                text,
                crate::chunked_typing::MAX_UTF16_CHUNK_UNITS,
            )
            .into_iter()
            .map(str::to_owned)
            .collect();
            let total = chunks.len();
            let mut cancel_guard = ChunkedCancelTaintGuard {
                adapter: self,
                device_id,
                armed: false,
            };
            for (idx, chunk) in chunks.into_iter().enumerate() {
                if idx > 0 {
                    cancel_guard.armed = true;
                }
                let res = self
                    .send_live_input_bound(
                        device_id,
                        control_epoch,
                        LiveInputEvent::Text { text: chunk },
                        opts(),
                    )
                    .await;
                match res {
                    Ok(ActionEffect::Done) => {
                        cancel_guard.armed = true;
                        if idx + 1 < total && !cfg!(test) {
                            tokio::time::sleep(std::time::Duration::from_millis(8)).await;
                        }
                    }
                    Ok(ActionEffect::NotSent) => {
                        if idx == 0 {
                            cancel_guard.armed = false;
                            return Ok(ActionEffect::NotSent);
                        }
                        self.mark_adapter_tainted(device_id);
                        cancel_guard.armed = false;
                        return Ok(ActionEffect::Unknown);
                    }
                    Ok(ActionEffect::Unknown) => {
                        self.mark_adapter_tainted(device_id);
                        cancel_guard.armed = false;
                        return Ok(ActionEffect::Unknown);
                    }
                    Err(err) => {
                        if idx == 0 {
                            cancel_guard.armed = false;
                            return Err(err);
                        }
                        self.mark_adapter_tainted(device_id);
                        cancel_guard.armed = false;
                        return Ok(ActionEffect::Unknown);
                    }
                }
            }
            cancel_guard.armed = false;
            return Ok(ActionEffect::Done);
        }
        self.send_live_input_bound(device_id, control_epoch, event, opts())
            .await
    }

    async fn send_live_input_bound(
        &self,
        device_id: &str,
        control_epoch: u64,
        event: LiveInputEvent,
        opts: LiveInputOpts<'_>,
    ) -> Result<ActionEffect, PhoneError> {
        let LiveInputOpts {
            target,
            preverified_fg,
            preverified_peer,
            skip_probe_if_preverified,
            move_segment,
        } = opts;
        if self.is_adapter_tainted(device_id) {
            return Err(PhoneError::TaintedSession {
                call_id: 0,
                reason: "session is tainted; observe and clear_taint before live input".to_owned(),
            });
        }
        if self.use_sidecar_for(device_id).await {
            let lifts_touch = event.lifts_touch();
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
            let touch_move_fast_peer =
                if matches!(event, LiveInputEvent::TouchMove { .. }) && preverified_fg.is_some() {
                    let (caps, peer) = self.sidecar_capabilities_with_peer().await;
                    if let (Some(orig), Some(curr)) = (preverified_peer, peer)
                        && orig != curr
                    {
                        return Err(PhoneError::ControlLocked(
                            "sidecar daemon identity changed mid-gesture; refusing fail-closed"
                                .to_owned(),
                        ));
                    }
                    if caps.foreground_binding
                        && caps.dispatch_security_guard
                        && (move_segment.is_none() || caps.atomic_swipe_secure_screening)
                    {
                        peer
                    } else {
                        None
                    }
                } else {
                    None
                };
            let (expected_fg, expected_peer) = if lifts_touch {
                (
                    preverified_fg
                        .map(str::to_owned)
                        .or_else(|| self.last_foreground_bundle(device_id)),
                    preverified_peer,
                )
            } else if skip_probe_if_preverified && let Some(fg) = preverified_fg {
                (Some(fg.to_owned()), preverified_peer)
            } else if let (Some(fg), Some(peer)) = (preverified_fg, touch_move_fast_peer) {
                if let Some(orig) = preverified_peer
                    && orig != peer
                {
                    return Err(PhoneError::ControlLocked(
                        "sidecar daemon identity changed mid-gesture; refusing fail-closed"
                            .to_owned(),
                    ));
                }
                // Sidecar enforces foreground, lock state, secure screen, curtain, and trajectory
                // screening atomically per TouchMove; host policy_guard still evaluates every move.
                let platform = self.resolve_device_platform(device_id).await;
                if let PolicyDecision::Deny { code, reason } =
                    self.policy_guard.evaluate(&PolicyContext {
                        device_id: device_id.to_owned(),
                        platform,
                        foreground_bundle: Some(fg.to_owned()),
                        allow_control: true,
                        method: "phone.live_input".to_owned(),
                        is_mutating: true,
                        secret_handle: None,
                    })
                {
                    return Err(PhoneError::PolicyDenied { code, reason });
                }
                (Some(fg.to_owned()), Some(peer))
            } else {
                let target = CommandTarget::with_epoch(device_id, control_epoch);
                let fresh = self
                    .verify_sidecar_mutation_foreground(
                        &target,
                        "phone.live_input",
                        None,
                        move_segment.is_some(),
                    )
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
                if let Some(orig) = preverified_peer
                    && fresh.expected_peer != Some(orig)
                {
                    return Err(PhoneError::ControlLocked(
                        "sidecar daemon identity changed mid-gesture; refusing fail-closed"
                            .to_owned(),
                    ));
                }
                if let (Some(expected), Some(actual)) = (preverified_fg, fresh.bundle.as_deref())
                    && !expected.eq_ignore_ascii_case(actual)
                {
                    return Err(PhoneError::PolicyDenied {
                        code: "foreground_changed".to_owned(),
                        reason: "foreground app changed during gesture".to_owned(),
                    });
                }
                if let Some((sx, sy, ex, ey)) = move_segment
                    && let Some(refusal) =
                        self.check_cached_swipe_security_coords(device_id, sx, sy, ex, ey)
                {
                    return Err(PhoneError::PolicyDenied {
                        code: refusal
                            .error_code
                            .unwrap_or_else(|| "policy_denied".to_owned()),
                        reason: "touch move intersects a newly detected secure element".to_owned(),
                    });
                }
                (fresh.bundle, fresh.expected_peer)
            };
            let is_continuation = lifts_touch || matches!(event, LiveInputEvent::TouchMove { .. });
            if !is_continuation && !crate::input_budget::has_input_budget() {
                return Err(PhoneError::PolicyDenied {
                    code: "deadline_exceeded".to_owned(),
                    reason: "too little cell time left before live input; nothing was sent"
                        .to_owned(),
                });
            }
            if !lifts_touch {
                target.check_pause()?;
            }
            return self
                .sidecar
                .live_input_with_foreground_bound(
                    device_id,
                    control_epoch,
                    &event,
                    expected_fg.as_deref(),
                    expected_peer,
                )
                .await;
        }
        let is_continuation =
            event.lifts_touch() || matches!(event, LiveInputEvent::TouchMove { .. });
        if !is_continuation && !crate::input_budget::has_input_budget() {
            return Err(PhoneError::PolicyDenied {
                code: "deadline_exceeded".to_owned(),
                reason: "too little cell time left before live input; nothing was sent".to_owned(),
            });
        }
        if !event.lifts_touch() {
            target.check_pause()?;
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
