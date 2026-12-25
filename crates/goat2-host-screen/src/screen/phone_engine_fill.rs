//! Secret-fill and control-lease handlers for [`Goat2PhoneEngine`].

use super::*;

impl Goat2PhoneEngine {
    pub(super) async fn handle_fill_secret(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_explicit_privacy_curtain(&binding.device_id)?;
        let raw_handle = parse_secret_handle_arg(args)?;
        let host_ref = crate::secrets::SecretRef::has_ref_prefix(&raw_handle)
            .then(|| crate::secrets::SecretRef::new(raw_handle.clone()));
        let handle = SecretHandle::new(raw_handle)
            .map_err(|_| invalid_arg("Invalid secret handle format."))?;
        let snapshot_id = parse_optional_snapshot_id(args)?;
        let ref_id = parse_optional_phone_ref_id(args, &["ref", "refId", "ref_id", "target"])?;
        let mode = match args.get("mode").and_then(Value::as_str) {
            Some("keypad") => FillSecretMode::Keypad,
            Some("ax_press") => FillSecretMode::AxPress,
            Some("text") => FillSecretMode::Text,
            None => {
                let is_android = matches!(
                    self.adapter.cached_device_platform(&binding.device_id),
                    Some(
                        goat2_phone::Platform::PhysicalAndroid
                            | goat2_phone::Platform::AndroidEmulator
                    )
                );
                if ref_id.is_some() || is_android {
                    FillSecretMode::Text
                } else {
                    FillSecretMode::Keypad
                }
            }
            Some(_) => {
                return Err(invalid_arg(
                    "fillSecret mode must be 'keypad', 'ax_press', or 'text'.",
                ));
            }
        };
        let command = PhoneCommand::FillSecret {
            handle,
            mode,
            snapshot_id,
            ref_id,
        };
        let Some(secret_ref) = host_ref else {
            let receipt = self
                .adapter
                .act(Self::command_target(binding), command)
                .await;
            return map_receipt(receipt, true);
        };
        if !secret_ref.is_well_formed() {
            return Err(invalid_arg(
                "fillSecret takes the secretRef returned by a secret request.",
            ));
        }
        if !self.host_secret_fill {
            return Err(refusal("secret_fill_unsupported"));
        }
        let Some(secrets) = ctx.secret_requests.clone() else {
            return Err(refusal("credential_unavailable"));
        };
        let foreground_bundle = self.adapter.last_foreground_bundle(&binding.device_id);
        let reply: std::sync::Mutex<Option<Result<PhoneReply, PhoneError>>> =
            std::sync::Mutex::new(None);
        let outcome = secrets
            .use_app_secret(
                &secret_ref,
                &ctx.thread,
                foreground_bundle.as_deref(),
                |value| {
                    let reply_slot = &reply;
                    let secret_ref = &secret_ref;
                    async move {
                        // An app can write what it is given into its log.
                        self.filled_secrets.remember(value.expose());
                        let Ok(value) = typeable_secret(value.expose()) else {
                            *reply_slot.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(Err(refusal("invalid_argument")));
                            return Ok::<_, std::convert::Infallible>(
                                crate::secrets::LoginDelivery::None,
                            );
                        };
                        if let Err(err) = self.require_input_budget(ctx, &binding.device_id) {
                            *reply_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(err));
                            return Ok::<_, std::convert::Infallible>(
                                crate::secrets::LoginDelivery::None,
                            );
                        }
                        let provider = Arc::new(HostSecretRefProvider {
                            secret_ref: secret_ref.clone(),
                            value: std::sync::Mutex::new(Some(value)),
                        });
                        let receipt = self
                            .adapter
                            .act_with_secret_provider(
                                Self::command_target(binding),
                                command,
                                provider,
                            )
                            .await;
                        let delivery =
                            if receipt.nothing_sent || receipt.effect == ActionEffect::NotSent {
                                crate::secrets::LoginDelivery::None
                            } else if receipt.verdict == CommandVerdict::Confirmed
                                && receipt.effect == ActionEffect::Done
                            {
                                crate::secrets::LoginDelivery::Complete
                            } else {
                                crate::secrets::LoginDelivery::Uncertain
                            };
                        *reply_slot.lock().unwrap_or_else(|p| p.into_inner()) =
                            Some(map_receipt(receipt, true));
                        Ok(delivery)
                    }
                },
            )
            .await;
        let recorded_reply = reply.into_inner().unwrap_or_else(|p| p.into_inner());
        use goat2_contracts::SecretRequestFailureReason as R;
        match outcome {
            Ok(_) => match recorded_reply {
                Some(r) => r,
                None => Err(refusal("secret_unavailable")),
            },
            Err(crate::secrets::UseError::Secret(err)) => {
                let may_have_landed = recorded_reply.as_ref().is_some_and(|r| match r {
                    Ok(ok) => ok.effect.may_have_landed(),
                    Err(e) => e.effect().may_have_landed(),
                });
                if may_have_landed {
                    return Err(PhoneError::new(
                        "secret_settlement_failed",
                        "Secret fill may have landed on the phone, but host secret settlement failed.",
                        Effect::Unknown,
                    ));
                }
                Err(refusal(match err.reason {
                    R::OriginBound | R::OriginMismatch | R::LoginRef | R::CardRef => {
                        "secret_scope_mismatch"
                    }
                    R::RefUnavailable | R::RefExpired | R::InvalidRef => "secret_not_found",
                    _ => "secret_unavailable",
                }))
            }
            Err(crate::secrets::UseError::Fill(_)) => Err(refusal("secret_unavailable")),
        }
    }

    pub(super) async fn handle_fill_login(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_explicit_privacy_curtain(&binding.device_id)?;
        let raw_handle = parse_secret_handle_arg(args)?;
        let secret_ref = crate::secrets::SecretRef::new(raw_handle.clone());
        // The user name of a login goes into an ordinary field, and the companion bridge types vault
        // values into password fields only.
        if goat2_phone::is_companion_id(&binding.device_id) {
            return Err(refusal("secret_fill_unsupported"));
        }
        if !secret_ref.is_well_formed() {
            return Err(invalid_arg(
                "fillLogin takes the secretRef returned by a login secret request.",
            ));
        }
        let handle = SecretHandle::new(raw_handle)
            .map_err(|_| invalid_arg("Invalid secret handle format."))?;
        let mode = match args.get("mode").and_then(Value::as_str) {
            None | Some("text") => FillSecretMode::Text,
            Some("keypad") => FillSecretMode::Keypad,
            Some("ax_press") => FillSecretMode::AxPress,
            Some(_) => {
                return Err(invalid_arg(
                    "fillLogin mode must be 'text', 'keypad', or 'ax_press'.",
                ));
            }
        };
        let snapshot_id = parse_optional_snapshot_id(args)?;
        let username_ref_id = parse_optional_phone_ref_id(
            args,
            &["usernameRefId", "username_ref_id", "usernameTarget"],
        )?;
        let password_ref_id = parse_optional_phone_ref_id(
            args,
            &["passwordRefId", "password_ref_id", "passwordTarget"],
        )?;
        if !self.host_secret_fill {
            return Err(refusal("secret_fill_unsupported"));
        }
        let Some(secrets) = ctx.secret_requests.clone() else {
            return Err(refusal("credential_unavailable"));
        };
        let foreground_bundle = self.adapter.last_foreground_bundle(&binding.device_id);
        let reply: std::sync::Mutex<Option<Result<PhoneReply, PhoneError>>> =
            std::sync::Mutex::new(None);
        let username_landed = std::sync::atomic::AtomicBool::new(false);
        let outcome = secrets
            .use_app_login(
                &secret_ref,
                &ctx.thread,
                foreground_bundle.as_deref(),
                |login_secret| {
                    let reply_slot = &reply;
                    let username_landed = &username_landed;
                    let secret_ref = &secret_ref;
                    let handle = handle.clone();
                    let snapshot_id = snapshot_id.clone();
                    let username_ref_id = username_ref_id.clone();
                    let password_ref_id = password_ref_id.clone();
                    async move {
                        self.filled_secrets
                            .remember(login_secret.password.as_str());
                        let Ok(user_val) = typeable_secret(login_secret.username.as_str()) else {
                            *reply_slot.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(Err(refusal("invalid_argument")));
                            return Ok::<_, std::convert::Infallible>(
                                crate::secrets::LoginDelivery::None,
                            );
                        };
                        let Ok(pass_val) = typeable_secret(login_secret.password.as_str()) else {
                            *reply_slot.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(Err(refusal("invalid_argument")));
                            return Ok(crate::secrets::LoginDelivery::None);
                        };
                        drop(login_secret);
                        if let Err(err) = self.require_input_budget(ctx, &binding.device_id) {
                            *reply_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(err));
                            return Ok(crate::secrets::LoginDelivery::None);
                        }

                        let user_provider = Arc::new(HostSecretRefProvider {
                            secret_ref: secret_ref.clone(),
                            value: std::sync::Mutex::new(Some(user_val)),
                        });
                        let user_cmd = PhoneCommand::FillSecret {
                            handle: handle.clone(),
                            mode: FillSecretMode::Text,
                            snapshot_id: snapshot_id.clone(),
                            ref_id: username_ref_id,
                        };
                        let user_receipt = self
                            .adapter
                            .act_with_secret_provider(
                                Self::command_target(binding),
                                user_cmd,
                                user_provider,
                            )
                            .await;
                        if user_receipt.nothing_sent || user_receipt.effect == ActionEffect::NotSent
                        {
                            *reply_slot.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(map_receipt(user_receipt, true));
                            return Ok(crate::secrets::LoginDelivery::None);
                        }
                        if user_receipt.verdict != CommandVerdict::Confirmed
                            || user_receipt.effect != ActionEffect::Done
                        {
                            *reply_slot.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(map_receipt(user_receipt, true));
                            return Ok(crate::secrets::LoginDelivery::Uncertain);
                        }
                        username_landed.store(true, std::sync::atomic::Ordering::SeqCst);

                        let pass_provider = Arc::new(HostSecretRefProvider {
                            secret_ref: secret_ref.clone(),
                            value: std::sync::Mutex::new(Some(pass_val)),
                        });
                        let pass_cmd = PhoneCommand::FillSecret {
                            handle,
                            mode,
                            snapshot_id,
                            ref_id: password_ref_id,
                        };
                        let pass_receipt = self
                            .adapter
                            .act_with_secret_provider(
                                Self::command_target(binding),
                                pass_cmd,
                                pass_provider,
                            )
                            .await;
                        if pass_receipt.verdict == CommandVerdict::Confirmed
                            && pass_receipt.effect == ActionEffect::Done
                        {
                            *reply_slot.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(Ok(PhoneReply {
                                    value: json!({
                                        "filled": true,
                                        "usernameFilled": true,
                                        "passwordFilled": true,
                                        "secretRef": "[REDACTED:login]",
                                    }),
                                    effect: Effect::Started,
                                    image: None,
                                }));
                            Ok(crate::secrets::LoginDelivery::Complete)
                        } else {
                            let code = pass_receipt
                                .error_code
                                .clone()
                                .unwrap_or_else(|| "password_fill_failed".to_owned());
                            let eff = if pass_receipt.nothing_sent
                                || pass_receipt.effect == ActionEffect::NotSent
                            {
                                Effect::Started
                            } else {
                                Effect::Unknown
                            };
                            *reply_slot.lock().unwrap_or_else(|p| p.into_inner()) =
                                Some(Err(PhoneError::new(
                                    "password_fill_failed",
                                    "Username was filled on the phone, but password fill did not complete.",
                                    eff,
                                )
                                .with_raw_code(SafeRefusalCode::parse_or_unknown(&code))));
                            Ok(crate::secrets::LoginDelivery::Partial)
                        }
                    }
                },
            )
            .await;
        let recorded_reply = reply.into_inner().unwrap_or_else(|p| p.into_inner());
        let any_landed = username_landed.load(std::sync::atomic::Ordering::SeqCst)
            || recorded_reply.as_ref().is_some_and(|r| match r {
                Ok(ok) => ok.effect.may_have_landed(),
                Err(e) => e.effect().may_have_landed(),
            });
        use goat2_contracts::SecretRequestFailureReason as R;
        match outcome {
            Ok(_) => match recorded_reply {
                Some(r) => r,
                None => Err(refusal("secret_unavailable")),
            },
            Err(crate::secrets::UseError::Secret(err)) => {
                if any_landed {
                    return Err(PhoneError::new(
                        "secret_settlement_failed",
                        "Login fill may have landed on the phone, but host secret settlement failed.",
                        Effect::Unknown,
                    ));
                }
                Err(refusal(match err.reason {
                    R::OriginBound | R::OriginMismatch | R::LoginRef | R::CardRef => {
                        "secret_scope_mismatch"
                    }
                    R::RefUnavailable | R::RefExpired | R::InvalidRef => "secret_not_found",
                    _ => "secret_unavailable",
                }))
            }
            Err(crate::secrets::UseError::Fill(_)) => {
                if any_landed {
                    Err(PhoneError::new(
                        "secret_settlement_failed",
                        "Login fill may have landed on the phone, but completion failed.",
                        Effect::Unknown,
                    ))
                } else {
                    Err(refusal("secret_unavailable"))
                }
            }
        }
    }

    pub(super) async fn handle_claim_control(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        match args {
            Value::Null => {}
            Value::Object(map) if map.is_empty() => {}
            _ => {
                return Err(invalid_arg(
                    "phone.claimControl takes no arguments; owner and preempt are host-owned.",
                ));
            }
        }
        if self.is_device_stopped(&binding.device_id) {
            return Err(refusal("control_paused"));
        }
        let owner = format!("screen-cell:{}", ctx.thread.as_str());
        let lease = match self
            .adapter
            .claim_control(&binding.device_id, owner.clone())
            .await
        {
            Ok(lease) => lease,
            Err(denied @ ControlLockDenied::AlreadyHeld { .. }) => {
                let policy = self.access_policy();
                if !policy
                    .has_open_session(&ctx.thread, &binding.device_id)
                    .await
                {
                    return Err(PhoneError::new(
                        "control_lock_denied",
                        "This thread has not opened a device session for this phone, and control is currently held or unavailable; nothing was sent.",
                        Effect::NotSent,
                    )
                    .with_next_step(
                        "Call device.open for this device first, then call phone.claimControl().",
                    )
                    .with_raw_code(SafeRefusalCode::parse_or_unknown("control_lock_denied"))
                    .with_detail(SafeRefusalCode::parse_or_unknown("device_session_required")));
                }
                if !self.is_device_stopped(&binding.device_id)
                    && self.require_collab(&binding.device_id).is_ok()
                    && let Some(lock) = self.adapter.lock_state(&binding.device_id).await
                    && !lock.paused
                    && lock.allow_control
                    && lock.control_epoch > 0
                    && let Some(existing_owner) = lock.owner.as_deref()
                    && existing_owner != owner.as_str()
                    && policy
                        .can_reclaim_stale_lease(&binding.device_id, existing_owner)
                        .await
                    && self
                        .adapter
                        .release_control(
                            &binding.device_id,
                            Some(existing_owner),
                            Some(lock.control_epoch),
                        )
                        .await
                        .is_ok()
                {
                    self.adapter
                        .claim_control(&binding.device_id, owner)
                        .await
                        .map_err(map_lock_denied)?
                } else {
                    return Err(map_lock_denied(denied));
                }
            }
            Err(denied) => return Err(map_lock_denied(denied)),
        };
        Ok(PhoneReply {
            value: json!({
                "deviceId": lease.device_id,
                "owner": lease.owner,
                "controlEpoch": lease.control_epoch,
                "binding": PhoneBinding {
                    device_id: binding.device_id.clone(),
                    control_epoch: Some(lease.control_epoch),
                    host: None,
                },
            }),
            effect: Effect::Started,
            image: None,
        })
    }

    pub(super) async fn handle_release_control(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
    ) -> Result<PhoneReply, PhoneError> {
        let owner = format!("screen-cell:{}", ctx.thread.as_str());
        let new_epoch = self
            .adapter
            .release_control(
                &binding.device_id,
                Some(owner.as_str()),
                binding.control_epoch,
            )
            .await
            .map_err(map_lock_denied)?;
        Ok(PhoneReply {
            value: json!({
                "deviceId": binding.device_id,
                "released": true,
                "controlEpoch": new_epoch,
                "binding": PhoneBinding {
                    device_id: binding.device_id.clone(),
                    control_epoch: None,
                    host: None,
                },
            }),
            effect: Effect::Started,
            image: None,
        })
    }
}
