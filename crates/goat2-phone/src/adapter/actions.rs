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
        // Before waiting for the device: another command can hold it over a pause and a resume.
        let target = target.fenced(&self.privacy_curtain);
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
        if (command.is_mutating() || matches!(command, PhoneCommand::Clipboard { .. }))
            && self.is_adapter_tainted(&target.device_id)
        {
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
            // Both transports share polling, curtain and completeness checks in crate::wait.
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
            ref ignore,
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
                // The pinned daemon's waitStable receipt lacks security flags. Require explicitly
                // clear background frames without replacing or exposing snapshots.
                let curtain = Arc::clone(&self.privacy_curtain);
                let mut settled = crate::wait::wait_until_stable_filtered(
                    method,
                    stable_ms,
                    timeout_ms,
                    ignore,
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
        // Taint permits HID release, but an uncertain dispatch still taints the session.
        let releases_hid = matches!(command, PhoneCommand::ReleaseHid);
        let effect_bearing = is_mutating || releases_hid;
        let method = command.method_name();
        let mut command = command;
        let use_sidecar = self.use_sidecar_for(&device_id).await;
        let mut receipt = if use_sidecar {
            match command {
                PhoneCommand::OpenUrl {
                    url,
                    target_bundle_id,
                } => {
                    self.note_sidecar_device(&device_id);
                    return self
                        .execute_sidecar_open_url(&target, url, target_bundle_id)
                        .await;
                }
                PhoneCommand::Clipboard {
                    action,
                    text,
                    scope,
                } => {
                    self.note_sidecar_device(&device_id);
                    return self
                        .execute_sidecar_clipboard(&target, action, text, scope)
                        .await;
                }
                _ => {}
            }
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
            let cached_snapshot = self.shown_snapshot_id(&device_id);
            if let Some(provider) = secret_override {
                return self
                    .execute_sidecar_secret_fill(&target, command, provider, cached_snapshot)
                    .await;
            }
            // Bind refs first so a guard probe cannot supply a missing caller snapshot.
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
            // Check foreground and policy before mutations (P1-3). OpenApp validates the target
            // instead. Home may leave a different app after screening it.
            let verified_fg = if is_mutating {
                let open_bundle = match &command {
                    PhoneCommand::OpenApp { bundle_id } => Some(bundle_id.as_str()),
                    _ => None,
                };
                let leaves_app = is_home(&command);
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
                        foreground::ForegroundCheck {
                            require_fresh_secure_boxes: require_fresh_boxes,
                            allow_unlocked_home_escape: leaves_app && !in_batch,
                            leaves_app,
                            live_only: false,
                        },
                    )
                    .await
                {
                    Ok(fg) => Some(fg),
                    Err(refusal) => return refusal,
                }
            } else {
                None
            };
            // Reject implicit refs if a concurrent observation evicted their snapshot.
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
                    let viewport = self
                        .last_observed
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&device_id)
                        .and_then(|obs| obs.viewport);
                    let Some(pinch_segs) = super::gestures::pinch_finger_segments(
                        *center_x, *center_y, *scale, *span_pt, viewport,
                    ) else {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("invalid_argument".to_owned()),
                            nothing_sent: true,
                            detail: json!({
                                "method": method,
                                "reason": "pinch finger coordinates must stay finite",
                            }),
                        };
                    };
                    for ((sx, sy), (ex, ey)) in pinch_segs {
                        if let Some(refusal) =
                            self.check_cached_swipe_security_coords(&device_id, sx, sy, ex, ey)
                        {
                            return refusal;
                        }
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
                    let viewport = self
                        .last_observed
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&device_id)
                        .and_then(|obs| obs.viewport);
                    let Some(rotate_segs) = super::gestures::rotate_finger_segments(
                        *center_x,
                        *center_y,
                        *angle_radians,
                        *radius_pt,
                        viewport,
                    ) else {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("invalid_argument".to_owned()),
                            nothing_sent: true,
                            detail: json!({
                                "method": method,
                                "reason": "rotate finger coordinates must stay finite",
                            }),
                        };
                    };
                    for ((sx, sy), (ex, ey)) in rotate_segs {
                        if let Some(refusal) =
                            self.check_cached_swipe_security_coords(&device_id, sx, sy, ex, ey)
                        {
                            return refusal;
                        }
                    }
                }
                PhoneCommand::PressKey { key }
                    if is_unsupported_legacy_sim_key_chord(key)
                        && self.resolve_device_platform(&device_id).await
                            == Platform::IosSimulator =>
                {
                    let (caps, _) = self.sidecar_capabilities_with_peer().await;
                    if !caps.key_chords {
                        return CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("unsupported_key_chord".to_owned()),
                            nothing_sent: true,
                            detail: json!({
                                "method": method,
                                "key": key,
                                "reason": "modifier key chords are unsupported by this iOS Simulator sidecar; use phone.type(target, text) instead",
                            }),
                        };
                    }
                }
                _ => {}
            }
            let act_fg = if matches!(command, PhoneCommand::OpenApp { .. }) {
                None
            } else {
                verified_fg.as_ref().and_then(|v| v.bundle.as_deref())
            };
            // Only the launch daemon can confirm activation on readback (#6349).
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
                // After a confirmed non-dispatch, Home can retry on a newly screened app.
                let result = if is_home(&command)
                    && refused_as_foreground_changed(&result)
                    && crate::input_budget::has_input_budget()
                {
                    let check = foreground::ForegroundCheck {
                        allow_unlocked_home_escape: !in_batch,
                        leaves_app: true,
                        live_only: true,
                        ..foreground::ForegroundCheck::default()
                    };
                    let live = match self
                        .verify_sidecar_mutation_foreground_inner(&target, method, None, check)
                        .await
                    {
                        Ok(live) => live,
                        Err(refusal) => return refusal,
                    };
                    if self.privacy_curtain.is_active(&device_id) {
                        return actions_surface::sidecar_refused(method, "privacy_curtain_active");
                    }
                    if !crate::input_budget::has_input_budget() {
                        return crate::input_budget::deadline_exceeded_receipt(method);
                    }
                    let app = live.bundle.as_deref();
                    self.sidecar
                        .act_with_foreground_bound(&target, &command, app, live.expected_peer)
                        .await
                } else {
                    result
                };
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
                        if is_mutating && r.effect != ActionEffect::NotSent {
                            self.mark_mutated_since_observe(&device_id);
                        }
                        if effect_bearing && r.effect.is_tainting() {
                            self.mark_adapter_tainted(&device_id);
                        }
                        r
                    }
                    Err(err) => {
                        if is_mutating {
                            self.mark_mutated_since_observe(&device_id);
                        }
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
        if use_sidecar {
            crate::refusal::normalize_policy_denied_receipt(&mut receipt);
            self.note_sidecar_pause_refusal(&device_id, &receipt).await;
        }
        if is_observe && receipt.verdict == CommandVerdict::Confirmed {
            if let Some(leak) = crate::guards::detect_sensitive_surface_leak(
                &self.sensitive_denylist,
                &receipt.detail,
            ) {
                self.distrust_last_observation(&device_id);
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some(leak.code.to_owned()),
                    nothing_sent: true,
                    detail: surface_reread::curtained_leak_detail(&leak, &receipt.detail),
                };
            }
            let mut guard = parse_cached_observation(&receipt);
            guard.surface_screened =
                crate::guards::detail_has_attested_surface_metadata(&receipt.detail);
            self.record_observed_snapshot(&device_id, guard, observe_started_gen);
        }
        receipt
    }
}

fn is_home(command: &PhoneCommand) -> bool {
    matches!(command, PhoneCommand::Button { button } if button.trim().eq_ignore_ascii_case("home"))
}

/// The sidecar refused because another app came to the front, and says that nothing was sent.
fn refused_as_foreground_changed(result: &Result<CommandReceipt, PhoneError>) -> bool {
    const CODE: &str = "foreground_changed";
    match result {
        Ok(receipt) => {
            receipt.verdict == CommandVerdict::Refused
                && receipt.effect == ActionEffect::NotSent
                && receipt.nothing_sent
                && match receipt.error_code.as_deref() {
                    Some("policy_denied") => {
                        crate::refusal::extract_embedded_policy_subcode(&receipt.detail)
                            == Some(CODE)
                    }
                    code => code == Some(CODE),
                }
        }
        Err(PhoneError::PolicyDenied { code, .. }) => code == CODE,
        Err(_) => false,
    }
}

/// Legacy sidecars through v0.1.0-alpha.18 paste modifier chords as text on iOS Simulator (#6589).
/// They handle `cmd+a` natively.
pub(super) fn is_unsupported_legacy_sim_key_chord(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if lower == "cmd+a" || !lower.contains('+') {
        return false;
    }
    let parts: Vec<&str> = lower.split('+').map(str::trim).collect();
    if parts.len() < 2 || parts.last().is_none_or(|k| k.is_empty()) {
        return false;
    }
    parts[..parts.len() - 1].iter().all(|m| {
        matches!(
            *m,
            "cmd"
                | "command"
                | "meta"
                | "super"
                | "ctrl"
                | "control"
                | "alt"
                | "opt"
                | "option"
                | "shift"
        )
    })
}

#[cfg(test)]
mod key_chord_tests {
    use super::is_unsupported_legacy_sim_key_chord;

    #[test]
    fn classifies_legacy_ios_simulator_modifier_chords() {
        for chord in [
            "cmd+v",
            "CMD+V",
            "command+v",
            "cmd+c",
            "cmd+x",
            "cmd+z",
            "cmd+shift+z",
            "ctrl+a",
            "opt+backspace",
            "alt+tab",
            "shift+enter",
        ] {
            assert!(
                is_unsupported_legacy_sim_key_chord(chord),
                "expected legacy chord refusal for {chord:?}"
            );
        }
        for allowed in [
            "cmd+a", "CMD+A", "enter", "return", "escape", "a", "+", "cmd+", "foo+bar",
        ] {
            assert!(
                !is_unsupported_legacy_sim_key_chord(allowed),
                "expected non-chord or natively-supported key for {allowed:?}"
            );
        }
    }
}
