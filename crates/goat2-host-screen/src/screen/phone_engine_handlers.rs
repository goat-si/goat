//! The per-method handlers of [`Goat2PhoneEngine`]: bind, observe, tap, type, swipe, press, open
//! app, fill secret and control claims.
use super::*;

impl Goat2PhoneEngine {
    pub(super) async fn handle_bind(
        &self,
        ctx: &PhoneCallCtx,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        if args.get("host").is_some() {
            return Err(remote_binding_refused());
        }
        let requested = args
            .get("deviceId")
            .or_else(|| args.get("device_id"))
            .or_else(|| args.get("target"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (device_id, discovered) = match requested {
            None | Some("auto") => match self.adapter.default_device_id().await {
                Ok(id) => (id, None),
                Err(AdapterError::DeviceNotFound(_)) => {
                    let report = self.adapter.discover_devices().await;
                    if let Some(id) = select_preferred_device_id(&report.devices) {
                        (id, Some(report.devices))
                    } else if let Some(first_err) = report.errors.first() {
                        return Err(map_discovery_error(&first_err.error));
                    } else {
                        return Err(PhoneError::new(
                            "device_not_found",
                            "No phone devices are currently connected or booted.",
                            Effect::NotSent,
                        )
                        .with_next_step(
                            "Connect a phone or boot an iOS Simulator and retry screen.phone().",
                        )
                        .with_raw_code(SafeRefusalCode::parse_or_unknown("device_not_found")));
                    }
                }
                Err(err) => return Err(map_bind_adapter_error(&err)),
            },
            Some(explicit) => {
                let alias = self.access_policy().resolve_device_alias(explicit).await;
                let match_candidate = |devices: &[DeviceDescriptor]| -> Option<String> {
                    find_device_match(devices, explicit)
                        .or_else(|| {
                            alias
                                .as_deref()
                                .and_then(|resolved| find_device_match(devices, resolved))
                        })
                        .map(|d| d.device_id.clone())
                };
                let current = self
                    .adapter
                    .try_list_devices()
                    .await
                    .map_err(|err| map_bind_adapter_error(&err))?;
                if let Some(matched_id) = match_candidate(&current) {
                    (matched_id, Some(current))
                } else {
                    let report = self.adapter.discover_devices().await;
                    if let Some(matched_id) = match_candidate(&report.devices) {
                        (matched_id, Some(report.devices))
                    } else if report.devices.is_empty()
                        && let Some(first_err) = report.errors.first()
                    {
                        return Err(map_discovery_error(&first_err.error));
                    } else {
                        let mut candidates = vec![explicit];
                        candidates.extend(alias.as_deref().filter(|a| *a != explicit));
                        let complete = report.errors.is_empty();
                        return Err(self
                            .unplugged_device_refusal(ctx, &candidates, complete)
                            .await);
                    }
                }
            }
        };

        let descriptor = match discovered {
            Some(devices) => devices.into_iter().find(|d| d.device_id == device_id),
            None => self
                .adapter
                .list_devices()
                .await
                .into_iter()
                .find(|d| d.device_id == device_id),
        };
        let mut control = self.adapter.lock_state(&device_id).await;
        let mutation_decision = self
            .access_policy()
            .check_mutation(&ctx.thread, &device_id)
            .await;
        let mutation_allowed = matches!(mutation_decision, PhoneAccessDecision::Allowed);
        if let (Some(lock), PhoneAccessDecision::Denied { code, .. }) =
            (control.as_mut(), &mutation_decision)
        {
            lock.allow_control = false;
            lock.owner = None;
            if is_paused_denial_code(code) {
                lock.paused = true;
            }
        }
        if self.is_device_stopped(&device_id)
            && let Some(lock) = control.as_mut()
        {
            lock.allow_control = false;
            lock.owner = None;
            lock.paused = true;
        }
        let expected_owner = format!("screen-cell:{}", ctx.thread.as_str());
        let now_ms = current_unix_epoch_ms();
        let rehydrated_epoch = if mutation_allowed {
            control.as_ref().and_then(|lock| {
                let not_expired = lock
                    .expires_at_ms
                    .is_none_or(|exp| now_ms > 0 && exp > now_ms);
                (lock.allow_control
                    && !lock.paused
                    && lock.control_epoch > 0
                    && not_expired
                    && lock.owner.as_deref() == Some(expected_owner.as_str()))
                .then_some(lock.control_epoch)
            })
        } else {
            None
        };
        let binding = PhoneBinding {
            device_id: device_id.clone(),
            control_epoch: rehydrated_epoch,
            host: None,
        };
        let mut value = json!({
            "deviceId": device_id,
            "binding": binding,
            "device": descriptor,
            "control": control,
        });
        if let Some(epoch) = rehydrated_epoch
            && let Some(obj) = value.as_object_mut()
        {
            obj.insert("controlEpoch".into(), json!(epoch));
        }
        Ok(PhoneReply {
            value,
            effect: Effect::NotSent,
            image: None,
        })
    }

    pub(super) async fn handle_observe(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_explicit_privacy_curtain(&binding.device_id)?;
        let include_image = args
            .get("screenshot")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || args
                .get("includeMedia")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let curtain_before = self.adapter.privacy_curtain().snapshot(&binding.device_id);
        let receipt = self
            .adapter
            .observe_with_image(Self::command_target(binding), include_image)
            .await;
        let curtain_after = self.adapter.privacy_curtain().snapshot(&binding.device_id);
        let confirmed_snapshot = (receipt.verdict == CommandVerdict::Confirmed)
            .then(|| receipt.snapshot_id.clone())
            .flatten();
        let mut reply = map_receipt(receipt, false)?;
        // #6348: report the curtain the input gate reads (`check_privacy_curtain`), so observe never
        // says false while input is refused `privacy_curtain_active`.
        if let Some(trigger) = self
            .curtain_trigger(&binding.device_id)
            .or((curtain_before.active || curtain_after.active).then_some("paused"))
            && let Some(obj) = reply.value.as_object_mut()
        {
            obj.insert("privacyCurtainActive".into(), json!(true));
            obj.insert("privacyCurtainTrigger".into(), json!(trigger));
        }
        if let Some(ref snapshot_id) = confirmed_snapshot
            && let Some(obj) = reply.value.as_object_mut()
            && !obj.contains_key("snapshotId")
        {
            obj.insert("snapshotId".into(), json!(snapshot_id.as_str()));
        }

        // A clean, fresh post-taint observation clears session taint (fail-closed: require explicit
        // `false` for lock/secure/curtain flags so missing/null fields never clear taint).
        // Run BEFORE attach_observe_image so an `image_too_large` error on screenshot attachment
        // cannot prevent a clean observation from clearing taint.
        let flag_false = |key: &str| reply.value.get(key).and_then(Value::as_bool) == Some(false);
        if let Some(snapshot_id) = confirmed_snapshot
            && !curtain_before.active
            && !curtain_after.active
            && curtain_before == curtain_after
            && flag_false("locked")
            && flag_false("secureScreenDetected")
            && flag_false("privacyCurtainActive")
            && let Err(err) = self
                .adapter
                .clear_taint(&binding.device_id, &snapshot_id)
                .await
        {
            tracing::warn!(
                target: "goat2_host_screen::screen::phone_port::engine",
                device_id = %binding.device_id,
                error = %err,
                "failed to clear phone session taint after clean observation"
            );
        }

        // Check full element list and privacy curtain before maxElements or byte truncation can
        // hide a secure element, and always strip raw screenshotBase64 from the JSON payload.
        super::super::observe_image::attach_observe_image(
            &mut reply,
            include_image,
            curtain_before,
            curtain_after,
            ctx.limits.image_bytes,
        )?;
        self.diagnostics.record_observe(
            &binding.device_id,
            &reply.value,
            reply.image.as_ref().map(|img| img.bytes.as_slice()),
        );
        self.diagnostics
            .attach_last_actions(&binding.device_id, &mut reply.value);

        if let Some(mut target_ref) = ctx.target_ref.clone()
            && let Some(obj) = target_ref.as_object_mut()
        {
            let next_gen = obj
                .get("generation")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .saturating_add(1);
            obj.insert("generation".into(), json!(next_gen));
            if let Some(val_obj) = reply.value.as_object_mut() {
                val_obj.insert("targetRef".into(), target_ref);
            }
        }

        // Last, so the cut measures the reply exactly as the cell will send it.
        let max_elements = args
            .get("maxElements")
            .and_then(Value::as_u64)
            .map(|n| usize::try_from(n).unwrap_or(usize::MAX));
        super::super::observe_image::fit_observe_elements(
            &mut reply.value,
            max_elements,
            ctx.limits.return_bytes as usize,
        );
        Ok(reply)
    }

    pub(super) async fn handle_tap(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        if let (Some(raw_x), Some(raw_y)) = (
            args.get("x").and_then(Value::as_f64),
            args.get("y").and_then(Value::as_f64),
        ) {
            let (x, y) = self
                .diagnostics
                .resolve_point(&binding.device_id, args, raw_x, raw_y)?;
            let hold_ms = args
                .get("holdMs")
                .or_else(|| args.get("hold_ms"))
                .and_then(Value::as_u64);
            return self.tap_point_with_hold(binding, x, y, hold_ms).await;
        }
        let (ref_id, snapshot_id) = parse_phone_ref_and_snapshot(args)?;
        // The snapshot the ref resolves against: the one named, else the one the adapter fills in.
        let resolved_snapshot = snapshot_id
            .clone()
            .or_else(|| self.adapter.cached_snapshot_id(&binding.device_id));
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::Tap {
                    ref_id: ref_id.clone(),
                    snapshot_id,
                },
            )
            .await;
        // The sidecar counts a container of the same window enclosing the target as covering it
        // (#4777); GOAT rechecks the same snapshot and taps the element's center only if nothing
        // real covers it.
        if receipt.verdict == CommandVerdict::Refused
            && receipt.effect == ActionEffect::NotSent
            && receipt.error_code.as_deref() == Some("target_covered")
            && let CoverRecheck::Clear {
                x,
                y,
                ignored_containers,
            } = self.adapter.recheck_covered_ref_tap(
                &binding.device_id,
                &ref_id,
                resolved_snapshot.as_ref(),
                &receipt.detail,
            )
        {
            let mut reply = self.tap_point(binding, x, y).await?;
            if let Some(obj) = reply.value.as_object_mut() {
                obj.insert("refId".into(), json!(ref_id));
                obj.insert(
                    "coverRecheck".into(),
                    json!({
                        "sidecarRefusal": "target_covered",
                        "ignoredContainers": ignored_containers,
                    }),
                );
            }
            return Ok(reply);
        }
        map_receipt(receipt, true)
    }

    /// Taps the point `(x, y)` using the sidecar's atomic `tap_point` capability when advertised,
    /// falling back to a touch begin, short dwell, and touch end otherwise.
    pub(super) async fn tap_point(
        &self,
        binding: &PhoneBinding,
        x: f64,
        y: f64,
    ) -> Result<PhoneReply, PhoneError> {
        self.tap_point_with_hold(binding, x, y, None).await
    }

    async fn tap_point_with_hold(
        &self,
        binding: &PhoneBinding,
        x: f64,
        y: f64,
        hold_ms: Option<u64>,
    ) -> Result<PhoneReply, PhoneError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(invalid_arg("Tap coordinates must be finite numbers."));
        }
        if let Some(receipt) = self
            .adapter
            .try_atomic_tap_point(Self::command_target(binding), x, y, hold_ms)
            .await
        {
            return map_receipt(receipt, true);
        }
        let Some(epoch) = binding.control_epoch else {
            return Err(PhoneError::new(
                "control_locked",
                "Phone is read-only; claim control before tapping coordinates.",
                Effect::NotSent,
            )
            .with_next_step("Call phone.claimControl() before mutating.")
            .with_raw_code(SafeRefusalCode::parse_or_unknown("control_locked")));
        };
        let begin = self
            .adapter
            .send_live_input(
                &binding.device_id,
                epoch,
                LiveInputEvent::TouchBegin {
                    contact_id: 1,
                    x,
                    y,
                    edge: DigitizerEdge::None,
                },
            )
            .await
            .map_err(|err| map_adapter_error(&err, Effect::NotSent))?;
        match begin {
            ActionEffect::Done => {}
            ActionEffect::NotSent => {
                return Err(PhoneError::new(
                    "phone_refused",
                    "Phone touch begin was not sent.",
                    Effect::NotSent,
                ));
            }
            ActionEffect::Unknown => return Err(unknown_phone_error("touch_begin_unknown")),
        }
        // TouchBegin already landed on the wire; any TouchEnd fault is conservatively Unknown.
        // Hold, then lift, in a task of its own: if this call is cancelled during the dwell
        // the touch is still lifted instead of being left down on the phone.
        let adapter = Arc::clone(&self.adapter);
        let device_id = binding.device_id.clone();
        let end = tokio::spawn(async move {
            tokio::time::sleep(PHONE_TAP_DWELL).await;
            adapter
                .send_live_input(
                    &device_id,
                    epoch,
                    LiveInputEvent::TouchEnd {
                        contact_id: 1,
                        x,
                        y,
                    },
                )
                .await
        })
        .await
        .map_err(|_| unknown_phone_error("touch_end_unknown"))?
        .map_err(|err| map_adapter_error(&err, Effect::Unknown))?;
        match end {
            // Both touch events were delivered; nothing here checked that the screen changed.
            ActionEffect::Done => Ok(PhoneReply {
                value: json!({
                    "method": "phone.tap",
                    "verdict": "delivered",
                    "screenVerified": false,
                    "x": x,
                    "y": y,
                }),
                effect: Effect::Started,
                image: None,
            }),
            ActionEffect::NotSent | ActionEffect::Unknown => {
                Err(unknown_phone_error("touch_end_unknown"))
            }
        }
    }

    pub(super) async fn handle_type(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let (ref_id, snapshot_id) = parse_phone_ref_and_snapshot(args)?;
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_arg("phone.type requires a text string."))?
            .to_owned();
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::Fill {
                    ref_id,
                    text,
                    snapshot_id,
                },
            )
            .await;
        map_receipt(receipt, true)
    }

    pub(super) async fn handle_swipe(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let raw_start_x = args
            .get("startX")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric startX."))?;
        let raw_start_y = args
            .get("startY")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric startY."))?;
        let raw_end_x = args
            .get("endX")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric endX."))?;
        let raw_end_y = args
            .get("endY")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric endY."))?;
        let (start_x, start_y) =
            self.diagnostics
                .resolve_point(&binding.device_id, args, raw_start_x, raw_start_y)?;
        let (end_x, end_y) =
            self.diagnostics
                .resolve_point(&binding.device_id, args, raw_end_x, raw_end_y)?;
        let duration_ms = args
            .get("durationMs")
            .and_then(Value::as_u64)
            .unwrap_or(250);
        let motion = match args.get("motion").and_then(Value::as_str) {
            None | Some("flick") => SwipeMotion::Flick,
            Some("place") => SwipeMotion::Place,
            Some(_) => return Err(invalid_arg("swipe motion must be 'flick' or 'place'.")),
        };
        let edge = match args.get("edge").and_then(Value::as_str) {
            None | Some("none") => DigitizerEdge::None,
            Some("top") => DigitizerEdge::Top,
            Some("bottom") => DigitizerEdge::Bottom,
            Some("left") => DigitizerEdge::Left,
            Some("right") => DigitizerEdge::Right,
            Some(_) => {
                return Err(invalid_arg(
                    "swipe edge must be none, top, bottom, left, or right.",
                ));
            }
        };
        let receipt = self
            .adapter
            .swipe_with_options(
                Self::command_target(binding),
                SwipeRequest {
                    start_x,
                    start_y,
                    end_x,
                    end_y,
                    duration_ms,
                    motion,
                    edge,
                },
            )
            .await;
        map_receipt(receipt, true)
    }

    pub(super) async fn handle_press(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let button = parse_nonempty_str(args, "button", "key")?;
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::Button { button },
            )
            .await;
        map_receipt(receipt, true)
    }

    pub(super) async fn handle_open_app(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let bundle_id = parse_nonempty_str(args, "bundleId", "bundle_id")?;
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::OpenApp { bundle_id },
            )
            .await;
        map_receipt(receipt, true)
    }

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
        // A host secret ref: reserved in this cell's store for the whole device command, and handed
        // to the engine only when it resolves the handle, after every device fence passed. A receipt
        // that says nothing was sent puts the ref back; any other outcome spends it.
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
                        let Ok(value) = typeable_secret(value.expose()) else {
                            *reply_slot.lock().unwrap() = Some(Err(refusal("invalid_argument")));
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
                        *reply_slot.lock().unwrap() = Some(map_receipt(receipt, true));
                        Ok(delivery)
                    }
                },
            )
            .await;
        let recorded_reply = reply.into_inner().unwrap();
        use goat2_contracts::SecretRequestFailureReason as R;
        match outcome {
            Ok(_) => match recorded_reply {
                Some(r) => r,
                None => Err(refusal("secret_unavailable")),
            },
            Err(crate::secrets::UseError::Secret(err)) => {
                // Preserve an already-landed effect when post-fill settlement fails rather than
                // claiming nothing was sent.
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
                        let Ok(user_val) = typeable_secret(login_secret.username.as_str()) else {
                            *reply_slot.lock().unwrap() = Some(Err(refusal("invalid_argument")));
                            return Ok::<_, std::convert::Infallible>(
                                crate::secrets::LoginDelivery::None,
                            );
                        };
                        let Ok(pass_val) = typeable_secret(login_secret.password.as_str()) else {
                            *reply_slot.lock().unwrap() = Some(Err(refusal("invalid_argument")));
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
                            *reply_slot.lock().unwrap() = Some(map_receipt(user_receipt, true));
                            return Ok(crate::secrets::LoginDelivery::None);
                        }
                        if user_receipt.verdict != CommandVerdict::Confirmed
                            || user_receipt.effect != ActionEffect::Done
                        {
                            *reply_slot.lock().unwrap() = Some(map_receipt(user_receipt, true));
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
                            *reply_slot.lock().unwrap() = Some(Ok(PhoneReply {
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
                            // Username already landed on the phone: never report Effect::NotSent
                            // even if the password step itself returned nothing_sent / NotSent.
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
                            *reply_slot.lock().unwrap() = Some(Err(PhoneError::new(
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
        let recorded_reply = reply.into_inner().unwrap();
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
        let owner = format!("screen-cell:{}", ctx.thread.as_str());
        let lease = self
            .adapter
            .claim_control(&binding.device_id, owner)
            .await
            .map_err(map_lock_denied)?;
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
