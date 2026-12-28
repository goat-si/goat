//! Two-phase 0600 UDS secret fill execution for [`Goat2PhoneAdapter`].

use super::*;

impl Goat2PhoneAdapter {
    /// Two-phase 0600 UDS secret fill (`prepare_fill_secret` -> resolve -> `commit_fill_secret`):
    /// never resolves secret bytes unless phase 1 succeeds on the sidecar.
    pub(super) async fn execute_sidecar_secret_fill(
        &self,
        target: &CommandTarget,
        command: PhoneCommand,
        provider: Arc<dyn SecretProvider>,
        cached_snapshot: Option<SnapshotId>,
    ) -> CommandReceipt {
        let device_id = &target.device_id;
        let method = command.method_name();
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
            .verify_sidecar_mutation_foreground(target, method, None, false)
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
                target,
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
        let platform = self.resolve_device_platform(device_id).await;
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
        // Resolving can wait for a person. An error of the commit itself counts as an unknown effect, so this comes before it.
        if let Err(err) = target.check_pause() {
            drop(secret);
            return sidecar_error_receipt(method, &err, true);
        }
        let commit_res = self
            .sidecar
            .commit_fill_secret_bound(
                target,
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
                    self.mark_adapter_tainted(device_id);
                }
                r
            }
            Err(err) => {
                self.mark_adapter_tainted(device_id);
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
        self.note_sidecar_pause_refusal(device_id, &receipt).await;
        receipt
    }
}
