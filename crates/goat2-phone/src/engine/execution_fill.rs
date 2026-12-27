//! Fail-closed `FillSecret` execution on [`CommandEngine`].

use super::*;
use crate::protocol::SecretHandle;

impl CommandEngine {
    #[allow(clippy::too_many_arguments)] // -- internal helper tying fill_secret fences to receipt accounting
    pub(super) async fn execute_fill_secret(
        &self,
        device_id: &str,
        method: &'static str,
        driver: Arc<dyn PhoneDriver>,
        platform: Platform,
        last_obs: Option<Observation>,
        active_epoch: u64,
        call_id: u64,
        active_snapshot: Option<SnapshotId>,
        curtain_before: crate::guards::CurtainSnapshot,
        handle: SecretHandle,
        mode: FillSecretMode,
        snapshot_id: Option<SnapshotId>,
        ref_id: Option<String>,
        secret_override: Option<Arc<dyn SecretProvider>>,
    ) -> CommandReceipt {
        let Some(obs) = last_obs.as_ref() else {
            return refused(None, "no_active_snapshot", json!({ "method": method }));
        };
        if let Some(expected) = snapshot_id
            && expected != obs.snapshot_id
        {
            return refused(
                active_snapshot,
                "stale_snapshot",
                json!({ "method": method }),
            );
        }
        // Fresh pre-resolve live foreground/security probe before acquiring our curtain hold or
        // resolving/spending any one-use secret handle.
        let pre_live = match driver.peek_observation(device_id).await {
            Ok(live) => live,
            Err(_) => {
                return refused(
                    active_snapshot,
                    "foreground_app_unknown",
                    json!({ "method": method, "code": "foreground_app_unknown" }),
                );
            }
        };
        if pre_live.secure_screen_detected {
            return refused(
                active_snapshot,
                "secure_screen_detected",
                json!({ "method": method, "code": "secure_screen_detected" }),
            );
        }
        let Some(provider) = secret_override.as_ref().or(self.secret_provider.as_ref()) else {
            if pre_live.locked != Some(true) && !has_secure_field(&pre_live) {
                return refused(
                    active_snapshot,
                    "no_secure_target_detected",
                    json!({ "method": method }),
                );
            }
            return refused(
                active_snapshot,
                "secret_provider_unavailable",
                json!({ "method": method }),
            );
        };
        let host_held = provider.requires_unlocked_device();
        let Some(pre_fg) = pre_live
            .foreground_bundle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            let code = if host_held {
                "secret_destination_refused"
            } else {
                "foreground_app_unknown"
            };
            return refused(
                active_snapshot,
                code,
                json!({ "method": method, "code": code }),
            );
        };
        if let Some(denial) = self.evaluate_live_bundle_policy(
            device_id,
            platform,
            pre_fg,
            method,
            Some(handle.clone()),
            active_snapshot.clone(),
        ) {
            return denial;
        }
        if let Some(prev_fg) = obs
            .foreground_bundle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !prev_fg.eq_ignore_ascii_case(pre_fg)
        {
            return refused(
                active_snapshot,
                "foreground_changed",
                json!({
                    "method": method,
                    "code": "foreground_changed",
                    "expectedForegroundBundle": prev_fg,
                    "actualForegroundBundle": pre_fg,
                }),
            );
        }
        if let Err(code) =
            fill_target_check(obs, host_held).and_then(|()| fill_target_check(&pre_live, host_held))
        {
            return refused(active_snapshot, code, json!({ "method": method }));
        }
        if host_held && !driver.capabilities().supports_zero_touch_secret {
            return refused(
                active_snapshot,
                "secret_fill_unsupported",
                json!({ "method": method }),
            );
        }
        if let Err(code) = self
            .recheck_pre_dispatch_fences(
                device_id,
                active_epoch,
                curtain_before,
                Some(&obs.snapshot_id),
            )
            .await
        {
            return refused(active_snapshot, code, json!({ "method": method }));
        }
        let _hold = self.privacy_curtain.acquire_device_hold(device_id);
        let curtain_with_hold = self.privacy_curtain.snapshot(device_id);
        let expected_hold_epoch = crate::guards::CurtainEpoch {
            global_epoch: curtain_before.epoch.global_epoch,
            device_epoch: curtain_before.epoch.device_epoch.saturating_add(1),
        };
        if self.privacy_curtain.is_global_curtain()
            || curtain_with_hold.epoch != expected_hold_epoch
        {
            return refused(
                active_snapshot,
                "privacy_curtain_active",
                json!({ "method": method }),
            );
        }
        let scope = SecretAccessScope {
            device_id: device_id.to_owned(),
            platform,
            foreground_bundle: Some(pre_fg.to_owned()),
            operation: "fill_secret".to_owned(),
            target_field: None,
        };
        let secret = match provider.resolve(&handle, &scope).await {
            Ok(s) => s,
            Err(err) => {
                return refused(
                    active_snapshot,
                    error_code_for(&err),
                    json!({
                        "method": method,
                        "secretHandle": handle.redacted_tag(),
                        "error": err.to_string(),
                    }),
                );
            }
        };
        // Post-resolve live foreground/security probe & final fence recheck for BOTH host-held
        // and device-held secrets so an app switch, lock change, or pause during resolve() never
        // types a secret into the wrong screen.
        let post_live = match driver.peek_observation(device_id).await {
            Ok(live) => live,
            Err(_) => {
                drop(secret);
                return refused(
                    active_snapshot,
                    "foreground_app_unknown",
                    json!({ "method": method, "code": "foreground_app_unknown" }),
                );
            }
        };
        if post_live.secure_screen_detected {
            drop(secret);
            return refused(
                active_snapshot,
                "secure_screen_detected",
                json!({ "method": method, "code": "secure_screen_detected" }),
            );
        }
        let Some(post_fg) = post_live
            .foreground_bundle
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            drop(secret);
            let code = if host_held {
                "secret_destination_refused"
            } else {
                "foreground_app_unknown"
            };
            return refused(
                active_snapshot,
                code,
                json!({ "method": method, "code": code }),
            );
        };
        if let Some(denial) = self.evaluate_live_bundle_policy(
            device_id,
            platform,
            post_fg,
            method,
            Some(handle.clone()),
            active_snapshot.clone(),
        ) {
            drop(secret);
            return denial;
        }
        if !post_fg.eq_ignore_ascii_case(pre_fg) {
            drop(secret);
            return refused(
                active_snapshot,
                "foreground_changed",
                json!({
                    "method": method,
                    "code": "foreground_changed",
                    "expectedForegroundBundle": pre_fg,
                    "actualForegroundBundle": post_fg,
                }),
            );
        }
        if let Err(code) = fill_target_check(&post_live, host_held) {
            drop(secret);
            return refused(active_snapshot, code, json!({ "method": method }));
        }
        if self.privacy_curtain.is_global_curtain()
            || self.privacy_curtain.snapshot(device_id) != curtain_with_hold
        {
            drop(secret);
            return refused(
                active_snapshot,
                "privacy_curtain_active",
                json!({ "method": method }),
            );
        }
        if let Err(code) = self
            .fill_fences_still_hold(device_id, active_epoch, &obs.snapshot_id)
            .await
        {
            drop(secret);
            return refused(active_snapshot, code, json!({ "method": method }));
        }
        let detail = json!({
            "method": method,
            "secret": handle.redacted_tag(),
            "mode": mode,
            "provider": provider.provider_id(),
        });
        let res = driver
            .fill_secret_at(
                device_id,
                mode,
                &obs.snapshot_id,
                ref_id.as_deref(),
                &secret,
                active_epoch,
            )
            .await;
        drop(secret);
        drop(_hold);
        // The driver held the plaintext: its error text never leaves the engine, only its code.
        let res = match res {
            Err(err) if !matches!(err, PhoneError::Transport(_)) => {
                let code = error_code_for(&err);
                drop(err);
                return refused(active_snapshot, code, detail);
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

    /// Re-checks, after a host-held secret was resolved, that nothing changed while it resolved:
    /// no emergency stop, the same live control epoch (not paused, revoked or expired), no taint or
    /// pending wait-auth, and the observation the fill was checked against is still the latest.
    pub(super) async fn fill_fences_still_hold(
        &self,
        device_id: &str,
        active_epoch: u64,
        snapshot_id: &SnapshotId,
    ) -> Result<(), &'static str> {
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
        match &session.last_observation {
            Some(latest) if &latest.snapshot_id == snapshot_id => Ok(()),
            _ => Err("stale_snapshot"),
        }
    }

    #[allow(clippy::too_many_arguments)] // -- internal helper tying effect receipt to taint state
    pub(super) async fn finalize_effect(
        &self,
        device_id: &str,
        method: &'static str,
        control_epoch: u64,
        call_id: u64,
        active_snapshot: Option<SnapshotId>,
        detail: Value,
        outcome: Result<ActionEffect, PhoneError>,
    ) -> CommandReceipt {
        match outcome {
            Ok(ActionEffect::Done) => CommandReceipt {
                verdict: CommandVerdict::Confirmed,
                effect: ActionEffect::Done,
                snapshot_id: active_snapshot,
                error_code: None,
                nothing_sent: false,
                detail,
            },
            Ok(ActionEffect::NotSent) => refused(active_snapshot, "action_not_sent", detail),
            Ok(ActionEffect::Unknown) => {
                self.record_taint(
                    device_id,
                    call_id,
                    control_epoch,
                    active_snapshot.clone(),
                    "unknown action effect",
                )
                .await;
                unverifiable(active_snapshot, "unknown_action_effect", method)
            }
            Err(PhoneError::Transport(_)) => {
                self.record_taint(
                    device_id,
                    call_id,
                    control_epoch,
                    active_snapshot.clone(),
                    "transport error during command",
                )
                .await;
                unverifiable(active_snapshot, "transport_error", method)
            }
            Err(err) => refused(
                active_snapshot,
                error_code_for(&err),
                json!({ "method": method, "reason": err.to_string() }),
            ),
        }
    }

    pub(super) async fn record_taint(
        &self,
        device_id: &str,
        call_id: u64,
        control_epoch: u64,
        snapshot_id: Option<SnapshotId>,
        reason: &str,
    ) {
        let mut state = self.state.lock().await;
        if let Some(session) = state.sessions.get_mut(device_id) {
            session.taint.record_effect(
                call_id,
                control_epoch,
                snapshot_id,
                ActionEffect::Unknown,
                reason,
            );
        }
    }

    /// Taints the session after a HID release whose outcome is unknown. The recovery boundary moves
    /// to the session's latest observation even when the session was already tainted, so only an
    /// observation taken after the release clears it.
    pub(super) async fn record_release_taint(&self, device_id: &str, control_epoch: u64) {
        let mut state = self.state.lock().await;
        let call_id = state.alloc_call_id();
        if let Some(session) = state.sessions.get_mut(device_id) {
            let snapshot_id = session
                .last_observation
                .as_ref()
                .map(|o| o.snapshot_id.clone());
            session.taint.record_effect(
                call_id,
                control_epoch,
                snapshot_id,
                ActionEffect::Unknown,
                "HID release outcome unknown",
            );
        }
    }
}
