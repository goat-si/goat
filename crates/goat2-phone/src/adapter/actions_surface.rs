//! Sidecar preflight security guards for `phone.openUrl` and `phone.clipboard` on
//! [`Goat2PhoneAdapter`].

use super::*;
use crate::guards::validate_open_url;
use crate::protocol::{ClipboardAction, ClipboardCapabilityScope, MAX_CLIPBOARD_BYTES};

impl Goat2PhoneAdapter {
    /// Validates `PhoneCommand::OpenUrl` and `PhoneCommand::Clipboard` before sidecar dispatch,
    /// returning `Some(refusal)` if blocked fail-closed.
    pub(super) async fn preflight_sidecar_surface_command(
        &self,
        target: &CommandTarget,
        command: &mut PhoneCommand,
    ) -> Option<CommandReceipt> {
        let device_id = &target.device_id;
        match command {
            PhoneCommand::OpenUrl {
                url,
                target_bundle_id,
            } => {
                let method = "phone.openUrl";
                let policy = self.url_policy();
                let validated = match validate_open_url(url, &policy) {
                    Ok(v) => v,
                    Err(err) => {
                        return Some(CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some(err.code().to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method, "code": err.code() }),
                        });
                    }
                };
                *url = validated.normalized;
                if let Some(bundle) = target_bundle_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if self.is_protected_app(bundle) {
                        return Some(CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some("hard_denied_app".to_owned()),
                            nothing_sent: true,
                            detail: json!({ "method": method, "code": "hard_denied_app" }),
                        });
                    }
                    let platform = self.resolve_device_platform(device_id).await;
                    if let PolicyDecision::Deny { code, .. } =
                        self.policy_guard.evaluate(&PolicyContext {
                            device_id: device_id.clone(),
                            platform,
                            foreground_bundle: Some(bundle.to_owned()),
                            allow_control: true,
                            method: method.to_owned(),
                            is_mutating: true,
                            secret_handle: None,
                        })
                    {
                        return Some(CommandReceipt {
                            verdict: CommandVerdict::Refused,
                            effect: ActionEffect::NotSent,
                            snapshot_id: None,
                            error_code: Some(code.clone()),
                            nothing_sent: true,
                            detail: json!({ "method": method, "code": code }),
                        });
                    }
                }
                None
            }
            PhoneCommand::Clipboard {
                action,
                text,
                scope,
            } => {
                let method = "phone.clipboard";
                match action {
                    ClipboardAction::Read => {
                        if text.is_some() {
                            return Some(CommandReceipt {
                                verdict: CommandVerdict::Refused,
                                effect: ActionEffect::NotSent,
                                snapshot_id: None,
                                error_code: Some("invalid_argument".to_owned()),
                                nothing_sent: true,
                                detail: json!({ "method": method }),
                            });
                        }
                    }
                    ClipboardAction::Write => {
                        let Some(payload) = text.as_deref() else {
                            return Some(CommandReceipt {
                                verdict: CommandVerdict::Refused,
                                effect: ActionEffect::NotSent,
                                snapshot_id: None,
                                error_code: Some("invalid_argument".to_owned()),
                                nothing_sent: true,
                                detail: json!({ "method": method }),
                            });
                        };
                        if payload.len() > MAX_CLIPBOARD_BYTES || payload.contains('\0') {
                            return Some(CommandReceipt {
                                verdict: CommandVerdict::Refused,
                                effect: ActionEffect::NotSent,
                                snapshot_id: None,
                                error_code: Some("invalid_argument".to_owned()),
                                nothing_sent: true,
                                detail: json!({ "method": method }),
                            });
                        }
                    }
                }
                let host_scope = self.clipboard_scope();
                let effective: ClipboardCapabilityScope = match *scope {
                    Some(req) => host_scope.intersect(req),
                    None => host_scope,
                };
                if !effective.allows(*action) {
                    return Some(CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("clipboard_scope_denied".to_owned()),
                        nothing_sent: true,
                        detail: json!({ "method": method, "code": "clipboard_scope_denied" }),
                    });
                }
                if self.privacy_curtain.is_active(device_id) {
                    return Some(CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some("privacy_curtain_active".to_owned()),
                        nothing_sent: true,
                        detail: json!({ "method": method }),
                    });
                }
                if let Some(refusal) = self.sidecar_wait_auth_refusal(device_id, method) {
                    return Some(refusal);
                }
                // Even for clipboard reads, verify live unlocked, uncurtained, non-protected foreground.
                if matches!(action, ClipboardAction::Read)
                    && let Err(refusal) = self
                        .verify_sidecar_mutation_foreground(target, method, None, false)
                        .await
                {
                    return Some(refusal);
                }
                None
            }
            _ => None,
        }
    }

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
        receipt
    }
}
