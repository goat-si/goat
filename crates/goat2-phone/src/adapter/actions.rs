//! Command and batch execution.

use super::*;

impl Goat2PhoneAdapter {
    pub(super) async fn act_with(
        &self,
        target: CommandTarget,
        command: PhoneCommand,
        secret_override: Option<Arc<dyn SecretProvider>>,
    ) -> CommandReceipt {
        self.act_with_options(target, command, secret_override, false)
            .await
    }

    pub(super) async fn act_with_options(
        &self,
        target: CommandTarget,
        command: PhoneCommand,
        secret_override: Option<Arc<dyn SecretProvider>>,
        in_batch: bool,
    ) -> CommandReceipt {
        let needs_lock = command.is_mutating() || matches!(command, PhoneCommand::ReleaseHid);
        if needs_lock {
            let dev_lock = self.device_recovery_lock(&target.device_id);
            let _recovery_guard = dev_lock.lock().await;
            return self
                .act_with_locked_options(target, command, secret_override, in_batch)
                .await;
        }
        self.act_with_locked_options(target, command, secret_override, in_batch)
            .await
    }

    pub(super) async fn act_with_locked(
        &self,
        target: CommandTarget,
        command: PhoneCommand,
        secret_override: Option<Arc<dyn SecretProvider>>,
    ) -> CommandReceipt {
        self.act_with_locked_options(target, command, secret_override, false)
            .await
    }

    pub(super) async fn act_with_locked_options(
        &self,
        target: CommandTarget,
        command: PhoneCommand,
        secret_override: Option<Arc<dyn SecretProvider>>,
        in_batch: bool,
    ) -> CommandReceipt {
        let idempotency_ctx = if command.is_mutating()
            && let Some(op_id) = target
                .command_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let fp = idempotency::command_payload_fingerprint(&target.device_id, &command);
            let lookup = self
                .idempotency
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .lookup(&target.device_id, op_id, &fp);
            match lookup {
                idempotency::IdempotencyLookup::Replay(cached) => return cached,
                idempotency::IdempotencyLookup::Conflict => {
                    return idempotency::operation_id_conflict_receipt(command.method_name());
                }
                idempotency::IdempotencyLookup::Miss => {
                    Some((target.device_id.clone(), op_id.to_owned(), fp))
                }
            }
        } else {
            None
        };
        let receipt = self
            .act_with_locked_options_inner(target, command, secret_override, in_batch)
            .await;
        if let Some((caller, op_id, fp)) = idempotency_ctx {
            self.idempotency
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record_if_consumed(&caller, &op_id, fp, &receipt);
        }
        receipt
    }

    async fn act_with_locked_options_inner(
        &self,
        target: CommandTarget,
        command: PhoneCommand,
        secret_override: Option<Arc<dyn SecretProvider>>,
        in_batch: bool,
    ) -> CommandReceipt {
        if command.is_mutating() && self.is_adapter_tainted(&target.device_id) {
            return CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("tainted_session".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": command.method_name(),
                    "reason": "session is tainted; observe and clear_taint before mutating",
                }),
            };
        }
        let device_id = target.device_id.clone();
        if let PhoneCommand::WaitFor { text, timeout_ms }
        | PhoneCommand::WaitGone { text, timeout_ms } = &command
        {
            // Waits only observe; they run here for sidecar and in-process devices alike so both get
            // the same polling, curtain and completeness rules (crate::wait).
            let mode = if matches!(command, PhoneCommand::WaitFor { .. }) {
                crate::wait::WaitMode::Appear
            } else {
                crate::wait::WaitMode::Gone
            };
            let curtain = Arc::clone(&self.privacy_curtain);
            return crate::wait::wait_for_text(
                command.method_name(),
                text,
                mode,
                *timeout_ms,
                || self.observe(target.clone()),
                || curtain.snapshot(&device_id),
            )
            .await;
        }
        if let PhoneCommand::WaitStable {
            stable_ms,
            timeout_ms,
        } = command
        {
            let method = command.method_name();
            let before = self.privacy_curtain.snapshot(&device_id);
            if before.active {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("privacy_curtain_active".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": method,
                        "reason": "privacy curtain active before waitStable",
                    }),
                };
            }
            let receipt = if self.use_sidecar_for(&device_id).await {
                // Sampled here from background observations: every frame must carry explicit clear
                // flags. The daemon's own waitStable reply carries none (the pinned agent-iphone
                // answers {method, stableMs, timeoutMs}), so it cannot prove the screen it waited on
                // was unlocked and uncurtained. Background frames never replace the caller's
                // snapshot, and the reply names none of them: waitStable shows no elements.
                let curtain = Arc::clone(&self.privacy_curtain);
                let mut settled = crate::wait::wait_until_stable(
                    method,
                    stable_ms,
                    timeout_ms,
                    || self.observe_background_for_wait(&target),
                    || curtain.snapshot(&device_id),
                )
                .await;
                settled.snapshot_id = None;
                if let Some(detail) = settled.detail.as_object_mut() {
                    detail.remove("snapshotId");
                }
                settled
            } else {
                self.engine
                    .execute_one_with_secret_provider(target, command, None)
                    .await
            };
            let after = self.privacy_curtain.snapshot(&device_id);
            if after.active
                || after != before
                || (receipt.verdict == CommandVerdict::Confirmed
                    && crate::wait::wait_stable_receipt_is_curtained(&receipt.detail))
            {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("privacy_curtain_active".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": method,
                        "reason": "privacy curtain, lock screen, or secure screen active during waitStable",
                    }),
                };
            }
            return receipt;
        }
        let is_observe = matches!(command, PhoneCommand::Observe);
        let observe_started_gen = if is_observe {
            self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1
        } else {
            0
        };
        let is_mutating = command.is_mutating();
        // Releasing the HID session is not an input (it stays allowed on a tainted session), but
        // once it is dispatched its outcome is as uncertain as any input: classify transport
        // failures and unknown effects honestly and taint, instead of reporting nothing sent.
        let releases_hid = matches!(command, PhoneCommand::ReleaseHid);
        let effect_bearing = is_mutating || releases_hid;
        let method = command.method_name();
        let mut command = command;
        let mut receipt = if self.use_sidecar_for(&device_id).await {
            if is_mutating && let Some(refusal) = self.sidecar_wait_auth_refusal(&device_id, method)
            {
                return refusal;
            }
            if is_mutating && self.privacy_curtain.is_active(&device_id) {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("privacy_curtain_active".to_owned()),
                    nothing_sent: true,
                    detail: json!({ "method": method }),
                };
            }
            if is_mutating && target.control_epoch.is_none() {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("control_locked".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": method,
                        "reason": "explicit controlEpoch is required for mutating sidecar actions",
                    }),
                };
            }
            let cached_snapshot = self
                .last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&device_id)
                .and_then(|o| o.snapshot_id.clone());
            // Two-phase 0600 UDS secret fill (`prepare_fill_secret` -> resolve -> `commit_fill_secret`):
            // never resolves secret bytes unless phase 1 succeeds on the sidecar.
            if let Some(provider) = secret_override {
                let PhoneCommand::FillSecret {
                    handle,
                    mode,
                    snapshot_id,
                    ref_id,
                } = command
                else {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("invalid_argument".to_owned()),
                        nothing_sent: true,
                        detail: json!({ "method": method }),
                    };
                };
                let Some(obs_snap) = snapshot_id.or(cached_snapshot) else {
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("no_active_snapshot".to_owned()),
                        nothing_sent: true,
                        detail: json!({ "method": method }),
                    };
                };
                let verified_fg = match self
                    .verify_sidecar_mutation_foreground(&target, method, None, false)
                    .await
                {
                    Ok(fg) => fg,
                    Err(refusal) => return refusal,
                };
                if !crate::input_budget::has_input_budget() {
                    return crate::input_budget::deadline_exceeded_receipt(method);
                }
                let prepared = match self
                    .sidecar
                    .prepare_fill_secret_bound(
                        &target,
                        obs_snap.as_str(),
                        ref_id.as_deref(),
                        verified_fg.bundle.as_deref(),
                        mode,
                        verified_fg.expected_peer,
                    )
                    .await
                {
                    Ok(p) if p.prepared && !p.prepare_token.trim().is_empty() => p,
                    Ok(_) => {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("secret_fill_refused".to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method }),
                        };
                    }
                    Err(PhoneError::Unimplemented(_)) => {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("secret_fill_unsupported".to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method }),
                        };
                    }
                    Err(err) => {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some(swipe_error_code(&err).to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method }),
                        };
                    }
                };
                let platform = self.resolve_device_platform(&device_id).await;
                let scope = SecretAccessScope {
                    device_id: device_id.clone(),
                    platform,
                    foreground_bundle: verified_fg.bundle.clone(),
                    operation: "fill_secret".to_owned(),
                    target_field: ref_id.clone(),
                };
                let secret = match provider.resolve(&handle, &scope).await {
                    Ok(s) => s,
                    Err(_) => {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("credential_unavailable".to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method }),
                        };
                    }
                };
                if !crate::input_budget::has_input_budget() {
                    drop(secret);
                    return crate::input_budget::deadline_exceeded_receipt(method);
                }
                let commit_res = self
                    .sidecar
                    .commit_fill_secret_bound(
                        &target,
                        &prepared.prepare_token,
                        secret.expose_for_driver(),
                        mode,
                        verified_fg.expected_peer,
                    )
                    .await;
                let receipt = match commit_res {
                    Ok(mut r) => {
                        crate::sidecar::scrub_receipt_secret(&mut r, secret.expose_for_driver());
                        if r.effect.is_tainting() {
                            self.mark_adapter_tainted(&device_id);
                        }
                        r
                    }
                    // The commit carried the secret: nothing proves it was not typed, so every
                    // error stays unknown and taints, keeping the sidecar's code for the agent.
                    Err(err) => {
                        self.mark_adapter_tainted(&device_id);
                        CommandReceipt {
                            verdict: CommandVerdict::Unverifiable,
                            effect: ActionEffect::Unknown,
                            snapshot_id: None,
                            error_code: Some(swipe_error_code(&err).to_owned()),
                            nothing_sent: false,
                            detail: json!({ "method": method }),
                        }
                    }
                };
                drop(secret);
                return receipt;
            }
            // Validate ref targets and snapshot binding BEFORE probing live foreground so an
            // unobserved Tap/Fill fails closed with `no_active_snapshot` and never fabricates a
            // cached snapshot from the foreground guard probe.
            match &mut command {
                PhoneCommand::Tap {
                    ref_id,
                    snapshot_id,
                }
                | PhoneCommand::Fill {
                    ref_id,
                    snapshot_id,
                    ..
                } => {
                    let valid_ref = ref_id
                        .strip_prefix("@e")
                        .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
                    if !valid_ref {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("invalid_argument".to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method, "reason": "expected @e<digits> ref" }),
                        };
                    }
                    if snapshot_id.is_none() {
                        if let Some(snap) = cached_snapshot.clone() {
                            *snapshot_id = Some(snap);
                        } else {
                            return CommandReceipt {
                                verdict: CommandVerdict::Refused,
                                effect: ActionEffect::NotSent,
                                snapshot_id: None,
                                error_code: Some("no_active_snapshot".to_owned()),
                                nothing_sent: true,
                                detail: json!({
                                    "method": method,
                                    "reason": "observe must succeed before targeting an @eN ref",
                                }),
                            };
                        }
                    }
                }
                _ => {}
            }
            // Tier-A fresh foreground verification on mutating sidecar calls (`P1-3`):
            // probes live foreground (or validates OpenApp target bundle) before dispatching,
            // failing closed on denied apps, unknown foreground, or foreground switch.
            let verified_fg = if is_mutating {
                let open_bundle = match &command {
                    PhoneCommand::OpenApp { bundle_id } => Some(bundle_id.as_str()),
                    _ => None,
                };
                let allow_unlocked_home_escape = !in_batch
                    && matches!(
                        &command,
                        PhoneCommand::Button { button } if button.trim().eq_ignore_ascii_case("home")
                    );
                let require_fresh_boxes = matches!(
                    command,
                    PhoneCommand::Swipe { .. }
                        | PhoneCommand::Pinch { .. }
                        | PhoneCommand::Rotate { .. }
                );
                match self
                    .verify_sidecar_mutation_foreground_inner(
                        &target,
                        method,
                        open_bundle,
                        require_fresh_boxes,
                        allow_unlocked_home_escape,
                    )
                    .await
                {
                    Ok(fg) => Some(fg),
                    Err(refusal) => return refusal,
                }
            } else {
                None
            };
            // If the cached snapshot was dropped (an observation without a snapshot ID landed)
            // after we bound an implicit/cached ref snapshot above, fail closed instead of sending
            // a snapshot ID the host no longer holds.
            if let PhoneCommand::Tap {
                snapshot_id: Some(bound),
                ..
            }
            | PhoneCommand::Fill {
                snapshot_id: Some(bound),
                ..
            } = &command
                && cached_snapshot.as_ref() == Some(bound)
                && self.cached_snapshot_id(&device_id).is_none()
            {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("stale_snapshot".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": method,
                        "reason": "cached snapshot was invalidated before dispatch; re-observe before targeting an @eN ref",
                    }),
                };
            }
            // Re-screen swipe / pinch / rotate coordinates against freshly probed security state.
            match &command {
                PhoneCommand::Swipe {
                    start_x,
                    start_y,
                    end_x,
                    end_y,
                    ..
                } => {
                    if let Some(refusal) = self.check_cached_swipe_security_coords(
                        &device_id,
                        f64::from(*start_x),
                        f64::from(*start_y),
                        f64::from(*end_x),
                        f64::from(*end_y),
                    ) {
                        return refusal;
                    }
                }
                PhoneCommand::Pinch {
                    center_x,
                    center_y,
                    scale,
                    span_pt,
                    ..
                } => {
                    if !center_x.is_finite()
                        || !center_y.is_finite()
                        || !scale.is_finite()
                        || *scale <= 0.0
                        || span_pt.is_some_and(|v| !v.is_finite() || v <= 0.0)
                    {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("invalid_argument".to_owned()),
                            nothing_sent: true,
                            detail: json!({
                                "method": method,
                                "reason": "pinch center, scale, and spanPt must be finite and positive",
                            }),
                        };
                    }
                    if let Some(refusal) = self.check_cached_swipe_security_coords(
                        &device_id, *center_x, *center_y, *center_x, *center_y,
                    ) {
                        return refusal;
                    }
                }
                PhoneCommand::Rotate {
                    center_x,
                    center_y,
                    angle_radians,
                    radius_pt,
                    ..
                } => {
                    if !center_x.is_finite()
                        || !center_y.is_finite()
                        || !angle_radians.is_finite()
                        || radius_pt.is_some_and(|v| !v.is_finite() || v <= 0.0)
                    {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("invalid_argument".to_owned()),
                            nothing_sent: true,
                            detail: json!({
                                "method": method,
                                "reason": "rotate center, angleRadians, and radiusPt must be finite",
                            }),
                        };
                    }
                    if let Some(refusal) = self.check_cached_swipe_security_coords(
                        &device_id, *center_x, *center_y, *center_x, *center_y,
                    ) {
                        return refusal;
                    }
                }
                _ => {}
            }
            let act_fg = if matches!(command, PhoneCommand::OpenApp { .. }) {
                None
            } else {
                verified_fg.as_ref().and_then(|v| v.bundle.as_deref())
            };
            // The daemon instance an `openApp` goes to: its dispatch is bound to it, so a settling
            // readback from the same instance speaks for the launch (#6349).
            let dispatch_peer = match command {
                PhoneCommand::OpenApp { .. } => self.sidecar_capabilities_with_peer().await.1,
                _ => None,
            };
            let expected_peer = verified_fg
                .as_ref()
                .and_then(|v| v.expected_peer)
                .or(dispatch_peer);
            if is_mutating && !crate::input_budget::has_input_budget() {
                return crate::input_budget::deadline_exceeded_receipt(method);
            }
            if let PhoneCommand::ScrollUntilVisible { ref options } = command {
                self.scroll_until_visible_sidecar(&target, options, act_fg, expected_peer)
                    .await
            } else {
                let dispatch_started = std::time::Instant::now();
                let result = self
                    .sidecar
                    .act_with_foreground_bound(&target, &command, act_fg, expected_peer)
                    .await;
                let result = match &command {
                    PhoneCommand::OpenApp { bundle_id } => {
                        self.settle_open_app(
                            &target,
                            bundle_id,
                            dispatch_started,
                            dispatch_peer,
                            result,
                        )
                        .await
                    }
                    _ => result,
                };
                match result {
                    Ok(r) => {
                        if effect_bearing && r.effect.is_tainting() {
                            self.mark_adapter_tainted(&device_id);
                        }
                        r
                    }
                    Err(err) => {
                        if effect_bearing && matches!(err, PhoneError::Transport(_)) {
                            self.mark_adapter_tainted(&device_id);
                        }
                        sidecar_error_receipt(method, &err, effect_bearing)
                    }
                }
            }
        } else {
            if is_mutating && !crate::input_budget::has_input_budget() {
                return crate::input_budget::deadline_exceeded_receipt(method);
            }
            let receipt = self
                .engine
                .execute_one_with_secret_provider(target, command, secret_override)
                .await;
            if releases_hid && receipt.effect.is_tainting() {
                self.mark_adapter_tainted(&device_id);
            }
            receipt
        };
        crate::protocol::redact_secure_element_values(&mut receipt.detail);
        if is_observe && receipt.verdict == CommandVerdict::Confirmed {
            if let Some(leak) = crate::guards::detect_sensitive_surface_leak(
                &self.sensitive_denylist,
                &receipt.detail,
            ) {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some(leak.code.to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.observe",
                        "reason": leak.reason,
                        "privacyCurtainActive": true,
                        "elements": [],
                    }),
                };
            }
            let mut guard = parse_cached_observation(&receipt);
            guard.surface_screened =
                crate::guards::detail_has_attested_surface_metadata(&receipt.detail);
            self.record_observed_snapshot(&device_id, guard, observe_started_gen);
        }
        receipt
    }

    /// Executes an ordered fail-closed batch of [`PhoneCommand`] steps.
    pub async fn act_batch(
        &self,
        target: impl Into<CommandTarget>,
        request: BatchActionRequest,
    ) -> BatchActionReceipt {
        let target = target.into();
        let has_mutating = request.steps.iter().any(PhoneCommand::is_mutating);
        // A HID release is allowed on a tainted session (it is not input), but its lost or unknown
        // outcome is as uncertain as input's: it counts for taint and error classification.
        let has_effect = has_mutating
            || request
                .steps
                .iter()
                .any(|step| matches!(step, PhoneCommand::ReleaseHid));
        if has_mutating && self.is_adapter_tainted(&target.device_id) {
            return BatchActionReceipt {
                completed_steps: 0,
                total_steps: request.steps.len(),
                halted: true,
                final_verdict: CommandVerdict::Refused,
                receipts: vec![CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("tainted_session".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.batch",
                        "reason": "session is tainted; observe and clear_taint before batch",
                    }),
                }],
            };
        }
        if self.use_sidecar_for(&target.device_id).await {
            if has_mutating
                && let Some(refusal) =
                    self.sidecar_wait_auth_refusal(&target.device_id, "phone.batch")
            {
                return BatchActionReceipt {
                    completed_steps: 0,
                    total_steps: request.steps.len(),
                    halted: true,
                    final_verdict: CommandVerdict::Refused,
                    receipts: vec![refusal],
                };
            }
            if has_mutating && self.privacy_curtain.is_active(&target.device_id) {
                return BatchActionReceipt {
                    completed_steps: 0,
                    total_steps: request.steps.len(),
                    halted: true,
                    final_verdict: CommandVerdict::Refused,
                    receipts: vec![CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("privacy_curtain_active".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.batch",
                            "reason": "privacy curtain is active; batch refused before sending",
                        }),
                    }],
                };
            }
            if has_mutating && target.control_epoch.is_none() {
                return BatchActionReceipt {
                    completed_steps: 0,
                    total_steps: request.steps.len(),
                    halted: true,
                    final_verdict: CommandVerdict::Refused,
                    receipts: vec![CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("control_locked".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.batch",
                            "reason": "explicit controlEpoch is required for mutating sidecar batch",
                        }),
                    }],
                };
            }
            let has_swipe_step = request
                .steps
                .iter()
                .any(|s| matches!(s, PhoneCommand::Swipe { .. }));
            // Capture the exact peer verified to support atomic trajectory screening so a daemon
            // replacement before foreground verification cannot slip an unscreened swipe batch
            // through to a less capable daemon.
            let swipe_atomic_peer = if has_swipe_step {
                let (caps, peer) = self.sidecar_capabilities_with_peer().await;
                if caps.atomic_swipe_secure_screening {
                    peer
                } else {
                    None
                }
            } else {
                None
            };
            let needs_stepwise_swipe_screening = has_swipe_step && swipe_atomic_peer.is_none();
            if request.steps.iter().any(is_wait_step) || needs_stepwise_swipe_screening {
                // Waits cannot run unguarded in one daemon batch, and swipes on a sidecar without
                // atomic trajectory screening must probe fresh secure boxes before each swipe step
                // (since earlier steps can change the screen). Run steps in order through
                // `act_with_options(..., in_batch = true)` so batch steps never trigger single-action
                // escapes (such as unlocked Home escape).
                let mut batch =
                    crate::batch::run_batch_steps(request.steps, request.stop_on_failure, |step| {
                        self.act_with_options(target.clone(), step, None, true)
                    })
                    .await;
                redact_batch_receipts(&mut batch);
                return batch;
            }
            let dev_lock = has_effect.then(|| self.device_recovery_lock(&target.device_id));
            let recovery_guard = match &dev_lock {
                Some(lock) => Some(lock.lock().await),
                None => None,
            };
            if has_mutating && self.is_adapter_tainted(&target.device_id) {
                return BatchActionReceipt {
                    completed_steps: 0,
                    total_steps: request.steps.len(),
                    halted: true,
                    final_verdict: CommandVerdict::Refused,
                    receipts: vec![CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("tainted_session".to_owned()),
                        nothing_sent: true,
                        detail: json!({
                            "method": "phone.batch",
                            "reason": "session is tainted; observe and clear_taint before batch",
                        }),
                    }],
                };
            }
            let batch_verified = if has_mutating {
                for step in &request.steps {
                    if let PhoneCommand::OpenApp { bundle_id } = step
                        && let Err(refusal) = self
                            .verify_sidecar_mutation_foreground(
                                &target,
                                "phone.open_app",
                                Some(bundle_id.as_str()),
                                false,
                            )
                            .await
                    {
                        return BatchActionReceipt {
                            completed_steps: 0,
                            total_steps: request.steps.len(),
                            halted: true,
                            final_verdict: CommandVerdict::Refused,
                            receipts: vec![refusal],
                        };
                    }
                }
                let has_non_open_mutation = request
                    .steps
                    .iter()
                    .any(|s| s.is_mutating() && !matches!(s, PhoneCommand::OpenApp { .. }));
                if has_non_open_mutation {
                    match self
                        .verify_sidecar_mutation_foreground(
                            &target,
                            "phone.batch",
                            None,
                            has_swipe_step,
                        )
                        .await
                    {
                        Ok(fg) => Some(fg),
                        Err(refusal) => {
                            return BatchActionReceipt {
                                completed_steps: 0,
                                total_steps: request.steps.len(),
                                halted: true,
                                final_verdict: CommandVerdict::Refused,
                                receipts: vec![refusal],
                            };
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };
            let batch_expected_fg = batch_verified.as_ref().and_then(|v| v.bundle.as_deref());
            let batch_expected_peer = batch_verified.as_ref().and_then(|v| v.expected_peer);
            if has_swipe_step && batch_expected_peer != swipe_atomic_peer {
                // Daemon changed between the atomic-screening check and foreground verification:
                // drop the batch-level recovery lock and run stepwise so every swipe step is
                // freshly screened against the active daemon's capabilities and secure boxes
                // (with `in_batch = true` so batch steps never receive single-action Home escape).
                drop(recovery_guard);
                let mut batch =
                    crate::batch::run_batch_steps(request.steps, request.stop_on_failure, |step| {
                        self.act_with_options(target.clone(), step, None, true)
                    })
                    .await;
                redact_batch_receipts(&mut batch);
                return batch;
            }
            if has_mutating && !crate::input_budget::has_input_budget() {
                return BatchActionReceipt {
                    completed_steps: 0,
                    total_steps: request.steps.len(),
                    halted: true,
                    final_verdict: CommandVerdict::Refused,
                    receipts: vec![crate::input_budget::deadline_exceeded_receipt(
                        "phone.batch",
                    )],
                };
            }
            let mut batch = match self
                .sidecar
                .batch_with_foreground_bound(
                    &target,
                    &request,
                    batch_expected_fg,
                    batch_expected_peer,
                )
                .await
            {
                Ok(r) => {
                    if has_effect && r.receipts.iter().any(|s| s.effect.is_tainting()) {
                        self.mark_adapter_tainted(&target.device_id);
                    }
                    r
                }
                Err(err) => {
                    if has_effect && matches!(err, PhoneError::Transport(_)) {
                        self.mark_adapter_tainted(&target.device_id);
                    }
                    let receipt = sidecar_error_receipt("phone.batch", &err, has_effect);
                    let final_verdict = receipt.verdict;
                    BatchActionReceipt {
                        completed_steps: 0,
                        total_steps: request.steps.len(),
                        halted: true,
                        final_verdict,
                        receipts: vec![receipt],
                    }
                }
            };
            redact_batch_receipts(&mut batch);
            return batch;
        }
        let dev_lock = has_effect.then(|| self.device_recovery_lock(&target.device_id));
        let _recovery_guard = match &dev_lock {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        if has_mutating && self.is_adapter_tainted(&target.device_id) {
            return BatchActionReceipt {
                completed_steps: 0,
                total_steps: request.steps.len(),
                halted: true,
                final_verdict: CommandVerdict::Refused,
                receipts: vec![CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some("tainted_session".to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.batch",
                        "reason": "session is tainted; observe and clear_taint before batch",
                    }),
                }],
            };
        }
        if has_mutating && !crate::input_budget::has_input_budget() {
            return BatchActionReceipt {
                completed_steps: 0,
                total_steps: request.steps.len(),
                halted: true,
                final_verdict: CommandVerdict::Refused,
                receipts: vec![crate::input_budget::deadline_exceeded_receipt(
                    "phone.batch",
                )],
            };
        }
        let mut batch = self.engine.execute_batch(target, request).await;
        redact_batch_receipts(&mut batch);
        batch
    }
}
