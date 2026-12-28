//! Multi-step batch execution on [`Goat2PhoneAdapter`].

use super::*;

impl Goat2PhoneAdapter {
    /// Executes an ordered fail-closed batch of [`PhoneCommand`] steps.
    pub async fn act_batch(
        &self,
        target: impl Into<CommandTarget>,
        request: BatchActionRequest,
    ) -> BatchActionReceipt {
        let target = target.into().fenced(&self.privacy_curtain);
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
            let has_surface_step = request.steps.iter().any(|s| {
                matches!(
                    s,
                    PhoneCommand::OpenUrl { .. } | PhoneCommand::Clipboard { .. }
                ) || matches!(
                    s,
                    PhoneCommand::PressKey { key }
                        if super::actions::is_unsupported_legacy_sim_key_chord(key)
                )
            });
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
            if request.steps.iter().any(is_wait_step)
                || needs_stepwise_swipe_screening
                || has_surface_step
            {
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
                    for step in &r.receipts {
                        self.note_receipt_lock(&target.device_id, step);
                    }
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
