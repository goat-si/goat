//! The per-method handlers of [`Goat2PhoneEngine`]: bind, observe, tap, type, swipe, press, open
//! app, fill secret and control claims.
use std::time::Duration;

use super::gestures::whole_option;
use super::*;

/// How long `phone.tap` holds the touch (`holdMs`), when the caller says so.
pub(super) fn tap_hold(args: &Value) -> Result<Option<Duration>, PhoneError> {
    whole_option(
        args,
        &["holdMs", "hold_ms"],
        1..=10_000,
        "phone.tap holdMs must be a whole number from 1 to 10000.",
    )
    .map(|hold| hold.map(Duration::from_millis))
}

const MAX_SNAPSHOT_ID_BYTES: usize = 128;

/// Reads the `phone.observe` options that reach the driver.
pub(super) fn observe_options(args: &Value) -> Result<goat2_phone::ObserveOptions, PhoneError> {
    let flag = |key: &str| match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(invalid_arg(
            "phone.observe screenshot, includeMedia and annotate must be booleans.",
        )),
    };
    let annotate = flag("annotate")?;
    let if_changed_since = match args.get("ifChangedSince") {
        None | Some(Value::Null) => None,
        Some(Value::String(id))
            if !id.trim().is_empty() && id.trim().len() <= MAX_SNAPSHOT_ID_BYTES =>
        {
            Some(id.trim().to_owned())
        }
        Some(_) => {
            return Err(invalid_arg(
                "phone.observe ifChangedSince must be the snapshotId of an earlier observation.",
            ));
        }
    };
    Ok(goat2_phone::ObserveOptions {
        // Marks are drawn on a screenshot, so asking for them asks for one.
        include_image: flag("screenshot")? || flag("includeMedia")? || annotate,
        annotate,
        if_changed_since,
    })
}

/// Keeps the driver's perceptual hash of the screen only as 16 hex digits, and only when the
/// screenshot it describes may be shown.
fn settle_screen_hash(value: &mut Value, may_show: bool) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    let hash = obj.remove("dhash64").and_then(|raw| match raw {
        Value::String(s) if s.len() <= 18 && s.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            Some(s)
        }
        Value::Number(n) => n.as_u64().map(|n| format!("{n:016x}")),
        _ => None,
    });
    if may_show && let Some(hash) = hash {
        obj.insert("dhash64".into(), json!(hash));
    }
}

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
                let (id, devices) = Box::pin(self.find_requested_phone(ctx, explicit)).await?;
                (id, Some(devices))
            }
        };

        let devices = match discovered {
            Some(devices) => devices,
            None => self.adapter.list_devices().await,
        };
        let listed = |devices: &[DeviceDescriptor], id: &str| {
            devices.iter().find(|d| d.device_id == id).cloned()
        };
        let mut device_id = device_id;
        let mut descriptor = listed(&devices, &device_id);
        // The phone picked without an id may still be connecting: wait for it, never move to another phone. One that
        // does not trust this computer needs a person, so a device that is ready goes first.
        if let Some(picked) = descriptor.as_ref().filter(|d| !rebind::is_ready(d)) {
            let ready: Vec<_> = if rebind::is_unauthorized(picked) {
                devices.into_iter().filter(rebind::is_ready).collect()
            } else {
                Vec::new()
            };
            let (id, devices) = match select_preferred_device_id(&ready) {
                Some(id) => (id, ready),
                None => Box::pin(self.find_requested_phone(ctx, &device_id)).await?,
            };
            descriptor = listed(&devices, &id);
            device_id = id;
        }
        if let Some(device) = descriptor.as_ref() {
            self.relist_bound_phone(ctx, device).await;
        }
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
        let mut options = observe_options(args)?;
        let include_image = options.include_image;
        let compares = options.if_changed_since.is_some();
        // After a person used the phone only a real observation lets the agent act again.
        if self.require_collab(&binding.device_id).is_err() {
            options.if_changed_since = None;
        }
        let skip_unchanged = match args.get("skipUnchanged") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(skip)) => *skip,
            Some(_) => return Err(invalid_arg("skipUnchanged must be a boolean.")),
        };
        let caller =
            super::super::observe_image::ScreenshotCallerKey::from_ids(&ctx.thread, &ctx.run_id);
        let cache_gen_before = self.screenshot_cache.device_generation(&binding.device_id);
        let shot_gen_before = self.screenshot_cache.shot_generation(&binding.device_id);
        let curtain_before = self.adapter.privacy_curtain().snapshot(&binding.device_id);
        let pre_context = if include_image {
            self.adapter
                .probe_pre_capture_context(&binding.device_id)
                .await
                .map(|raw| super::super::observe_image::extract_screen_context(&raw, None))
                .filter(super::super::observe_image::ScreenContext::is_populated)
        } else {
            None
        };
        let receipt = super::budget::with_read_budget(ctx, || {
            self.adapter
                .observe_with_options(Self::command_target(binding), &options)
        })
        .await;
        let curtain_after = self.adapter.privacy_curtain().snapshot(&binding.device_id);
        if receipt.verdict != CommandVerdict::Confirmed
            && matches!(
                receipt.error_code.as_deref(),
                Some(
                    "hard_denied_app"
                        | "blocked_bundle"
                        | "device_locked"
                        | "device_lock_state_unknown"
                        | "privacy_curtain_active"
                        | "secure_screen_detected"
                        | "secure_screen_active"
                        | "sensitive_window_visible"
                        | "surface_metadata_invalid"
                        | "recents_sensitive_preview"
                        | "sensitive_notification_shade"
                        | "secure_overlay_detected"
                        | "protected_surface"
                )
            )
        {
            self.screenshot_cache.evict_device(&binding.device_id);
        }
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
        // #6793: keep `observe().control.paused` consistent with the input/claim gate so observe
        // never reports `paused: false` while taps/claims fail with `control_paused`.
        let mutation_decision = self
            .access_policy()
            .check_mutation(&ctx.thread, &binding.device_id)
            .await;
        let policy_paused = matches!(
            mutation_decision,
            PhoneAccessDecision::Denied { code, .. } if is_paused_denial_code(code)
        );
        let control_paused = self.is_device_stopped(&binding.device_id)
            || policy_paused
            || reply
                .value
                .get("control")
                .and_then(|c| c.get("paused"))
                .and_then(Value::as_bool)
                == Some(true);
        if control_paused && let Some(obj) = reply.value.as_object_mut() {
            let pause_source = self
                .adapter
                .pause_source(&binding.device_id)
                .or(policy_paused.then_some(goat2_phone::PauseSource::Operator));
            match obj.get_mut("control").and_then(Value::as_object_mut) {
                Some(ctrl) => {
                    ctrl.insert("paused".into(), json!(true));
                    ctrl.insert("allowControl".into(), json!(false));
                    ctrl.insert("owner".into(), Value::Null);
                    if let Some(src) = pause_source {
                        ctrl.insert("pauseSource".into(), json!(src.as_str()));
                    }
                }
                None => {
                    let mut ctrl = serde_json::Map::new();
                    ctrl.insert("paused".into(), json!(true));
                    ctrl.insert("allowControl".into(), json!(false));
                    ctrl.insert("owner".into(), Value::Null);
                    if let Some(src) = pause_source {
                        ctrl.insert("pauseSource".into(), json!(src.as_str()));
                    }
                    obj.insert("control".into(), Value::Object(ctrl));
                }
            }
            if let Some(src) = pause_source {
                obj.insert("pauseSource".into(), json!(src.as_str()));
            }
        }
        if is_unchanged(&reply.value) {
            // The caller's own observation still stands: no cache, taint or ref changes.
            settle_screen_hash(&mut reply.value, true);
            return Ok(reply);
        }
        if compares && let Some(obj) = reply.value.as_object_mut() {
            obj.insert("unchanged".into(), json!(false));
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
        let flag_false =
            |val: &Value, key: &str| val.get(key).and_then(Value::as_bool) == Some(false);
        let mut taint_reason = "screen_not_clear";
        if let Some(snapshot_id) = confirmed_snapshot
            && !curtain_before.active
            && !curtain_after.active
            && curtain_before == curtain_after
            && flag_false(&reply.value, "locked")
            && flag_false(&reply.value, "secureScreenDetected")
            && flag_false(&reply.value, "privacyCurtainActive")
            && let Err(err) = self
                .adapter
                .clear_taint(&binding.device_id, &snapshot_id)
                .await
        {
            taint_reason = taint_clear_reason(&err, &reply.value);
            tracing::warn!(
                target: "goat2_host_screen::screen::phone_port::engine",
                device_id = %binding.device_id,
                error = %err,
                "failed to clear phone session taint after clean observation"
            );
        }
        // Input stays refused on a tainted session: say so here, or the caller observes forever.
        if self
            .adapter
            .is_tainted(&binding.device_id)
            .await
            .unwrap_or(false)
            && let Some(obj) = reply.value.as_object_mut()
        {
            obj.insert("sessionTainted".into(), json!(true));
            obj.insert("taintReason".into(), json!(taint_reason));
        }

        // Check full element list and privacy curtain before maxElements or byte truncation can
        // hide a secure element, and always strip raw screenshotBase64 from the JSON payload.
        let fg_bundle = reply
            .value
            .get("foregroundBundle")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let fg_is_protected = fg_bundle
            .as_deref()
            .is_some_and(|fg| self.adapter.is_protected_app(fg));
        if fg_is_protected && let Some(obj) = reply.value.as_object_mut() {
            obj.insert("privacyCurtainActive".into(), json!(true));
        }
        let has_pw_or_redacted = reply.value.get("hasPasswordField").and_then(Value::as_bool)
            == Some(true)
            || reply.value.get("tierBRedacted").and_then(Value::as_bool) == Some(true);
        let refused_for_privacy = curtain_before.active
            || curtain_after.active
            || curtain_before != curtain_after
            || !flag_false(&reply.value, "locked")
            || !flag_false(&reply.value, "secureScreenDetected")
            || !flag_false(&reply.value, "privacyCurtainActive")
            || fg_is_protected;
        let locked_or_curtained_or_protected =
            refused_for_privacy || has_pw_or_redacted || fg_bundle.is_none();
        if refused_for_privacy {
            self.screenshot_cache.evict_device(&binding.device_id);
        } else if locked_or_curtained_or_protected {
            self.screenshot_cache
                .evict_device_images(&binding.device_id);
        } else if let Some(fg) = fg_bundle.as_deref() {
            self.screenshot_cache
                .evict_mismatched_foreground(&binding.device_id, fg);
        }

        // Read only now, so a refusal or pause during the capture leaves nothing to compare with.
        // The cell host names the one picture the agent has (child/shot_dedupe.rs).
        let known = args.get("unchangedFromImageRef").and_then(Value::as_str);
        let last_shot = (include_image && skip_unchanged)
            .then(|| self.screenshot_cache.last_shot(&caller, &binding.device_id))
            .flatten()
            .filter(|last| known.is_none_or(|known| known == last.image_ref));
        let shot = super::super::observe_image::attach_observe_image_or_unchanged(
            &mut reply,
            include_image,
            curtain_before,
            curtain_after,
            ctx.limits.image_bytes,
            pre_context.as_ref(),
            last_shot.as_ref(),
        )?;
        match shot {
            Some(shot) => {
                self.screenshot_cache
                    .note_shot(&caller, &binding.device_id, shot_gen_before, shot);
                self.screenshot_cache.watch_shot_age();
            }
            // A withheld screenshot is a refusal: nothing seen before it is compared with later.
            None if include_image => self.screenshot_cache.evict_device(&binding.device_id),
            None => {}
        }
        super::super::observe_image::attach_observe_coordinate_metadata(
            &mut reply.value,
            reply.image.as_ref(),
        );
        let post_has_pw_or_redacted = reply.value.get("hasPasswordField").and_then(Value::as_bool)
            == Some(true)
            || reply.value.get("tierBRedacted").and_then(Value::as_bool) == Some(true);
        if reply.value.get("contextMismatch").and_then(Value::as_bool) == Some(true) {
            self.screenshot_cache.evict_device(&binding.device_id);
        } else if post_has_pw_or_redacted {
            self.screenshot_cache
                .evict_device_images(&binding.device_id);
        } else if !locked_or_curtained_or_protected
            && let Some(ref img) = reply.image
            && let Some(dims) = super::super::observe_image::image_pixel_dimensions(&img.bytes)
        {
            let screen_ctx =
                super::super::observe_image::extract_screen_context(&reply.value, Some(dims));
            let snap_id = reply
                .value
                .get("snapshotId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let _ = self.screenshot_cache.put_if_generation(
                &caller,
                &binding.device_id,
                cache_gen_before,
                super::super::observe_image::CachedPhoneScreenshot {
                    image: img.clone(),
                    context: screen_ctx,
                    snapshot_id: snap_id,
                    curtain_epoch: curtain_after.epoch,
                    image_dims: dims,
                },
            );
        }
        let has_masks = match reply.value.get("maskedRegions") {
            None | Some(Value::Null) => false,
            Some(regions) => regions.as_array().is_none_or(|r| !r.is_empty()),
        };
        settle_screen_hash(
            &mut reply.value,
            !locked_or_curtained_or_protected
                && !post_has_pw_or_redacted
                && !has_masks
                && (!include_image || reply.image.is_some()),
        );
        if options.annotate
            && (reply.image.is_none() || reply.value.get("annotated") != Some(&json!(true)))
            && let Some(obj) = reply.value.as_object_mut()
        {
            obj.insert("annotated".into(), json!(false));
        }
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
        let hold = tap_hold(args)?;
        if let (Some(raw_x), Some(raw_y)) = (
            args.get("x").and_then(Value::as_f64),
            args.get("y").and_then(Value::as_f64),
        ) {
            let (x, y) = self
                .diagnostics
                .resolve_point(&binding.device_id, args, raw_x, raw_y)?;
            return self.tap_point_with_hold(binding, x, y, hold).await;
        }
        if hold.is_some() {
            return Err(invalid_arg(
                "phone.tap holdMs works on a point only; pass { x, y } inside the element bounds to press and hold.",
            ));
        }
        let (ref_id, snapshot_id) = parse_phone_ref_and_snapshot(args)?;
        // The snapshot the ref resolves against: the one named, else the one the adapter fills in.
        let resolved_snapshot = snapshot_id
            .clone()
            .or_else(|| self.adapter.shown_snapshot_id(&binding.device_id));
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
        // When the sidecar refuses a ref tap for AX cover/occlusion (`target_covered`,
        // `occluded_by_higher_window`, `target_obscured_by_ime`), GOAT rechecks the same snapshot
        // against real security guards only (locked/curtain/secure element) and taps the target's
        // center directly if no secure element blocks it.
        let cover_refusal_code = match receipt.error_code.as_deref() {
            Some(
                code @ ("target_covered" | "occluded_by_higher_window" | "target_obscured_by_ime"),
            ) => Some(code),
            Some("policy_denied") => match receipt
                .detail
                .get("code")
                .and_then(Value::as_str)
                .or_else(|| goat2_phone::extract_embedded_policy_subcode(&receipt.detail))
            {
                Some(
                    code @ ("target_covered"
                    | "occluded_by_higher_window"
                    | "target_obscured_by_ime"),
                ) => Some(code),
                _ => None,
            },
            Some("driver_not_sent")
                if goat2_phone::extract_driver_not_sent_code(&receipt.detail)
                    == Some("occluded_by_higher_window") =>
            {
                Some("occluded_by_higher_window")
            }
            _ => None,
        };
        if receipt.verdict == CommandVerdict::Refused
            && receipt.effect == ActionEffect::NotSent
            && let Some(sidecar_refusal) = cover_refusal_code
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
            let mut reply = self.tap_point_after_cover_recheck(binding, x, y).await?;
            if let Some(obj) = reply.value.as_object_mut() {
                obj.insert("refId".into(), json!(ref_id));
                obj.insert(
                    "coverRecheck".into(),
                    json!({
                        "sidecarRefusal": sidecar_refusal,
                        "ignoredContainers": ignored_containers,
                    }),
                );
            }
            return Ok(reply);
        }
        map_receipt(receipt, true)
    }

    /// Taps the point `(x, y)` immediately after `coverRecheck` cleared a `target_covered`
    /// (`NotSent`) refusal from `act(Tap)`, reusing the foreground verification performed
    /// milliseconds earlier instead of repeating full pre-mutation probes.
    async fn tap_point_after_cover_recheck(
        &self,
        binding: &PhoneBinding,
        x: f64,
        y: f64,
    ) -> Result<PhoneReply, PhoneError> {
        self.tap_point_with_hold_opts(binding, x, y, None, true)
            .await
    }

    async fn tap_point_with_hold(
        &self,
        binding: &PhoneBinding,
        x: f64,
        y: f64,
        hold: Option<Duration>,
    ) -> Result<PhoneReply, PhoneError> {
        self.tap_point_with_hold_opts(binding, x, y, hold, false)
            .await
    }

    async fn tap_point_with_hold_opts(
        &self,
        binding: &PhoneBinding,
        x: f64,
        y: f64,
        hold: Option<Duration>,
        after_cover_recheck: bool,
    ) -> Result<PhoneReply, PhoneError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(invalid_arg("Tap coordinates must be finite numbers."));
        }
        let atomic = if after_cover_recheck {
            self.adapter
                .try_atomic_tap_point_after_cover_recheck(Self::command_target(binding), x, y)
                .await
        } else {
            let hold_ms = hold.and_then(|hold| u64::try_from(hold.as_millis()).ok());
            self.adapter
                .try_atomic_tap_point(Self::command_target(binding), x, y, hold_ms)
                .await
        };
        if let Some(receipt) = atomic {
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
        let dwell = hold.map_or(PHONE_TAP_DWELL, |hold| hold.max(PHONE_TAP_DWELL));
        let end = tokio::spawn(async move {
            tokio::time::sleep(dwell).await;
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
        let resolved_snapshot = snapshot_id
            .clone()
            .or_else(|| self.adapter.shown_snapshot_id(&binding.device_id));
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid_arg("phone.type requires a text string."))?
            .to_owned();
        if let Err(err) = crate::secrets::refuse_vault_fill_marker(&text) {
            return Err(PhoneError::new(
                err.code,
                crate::secrets::FILL_MARKER_ERROR_MESSAGE,
                Effect::NotSent,
            )
            .with_next_step(err.guidance));
        }
        match self.adapter.plan_fill(
            &binding.device_id,
            &ref_id,
            resolved_snapshot.as_ref(),
            &text,
        ) {
            goat2_phone::FillPlan::NotEditable => return Err(refusal("not_editable")),
            goat2_phone::FillPlan::FocusFirst { field } if binding.control_epoch.is_some() => {
                let snapshot = resolved_snapshot.as_ref();
                let typed = self.type_after_focus(binding, &ref_id, snapshot, &field, &text);
                if let Some(reply) = Box::pin(typed).await? {
                    return Ok(reply);
                }
            }
            _ => {}
        }
        if let Some(pieces) = self.long_text_pieces(&binding.device_id, &text) {
            let typed = self.type_long_text(binding, &ref_id, snapshot_id, &text, &pieces);
            return Box::pin(typed).await;
        }
        self.fill_ref(binding, &ref_id, snapshot_id, &text).await
    }

    /// Hands `text` for one field to the driver.
    pub(super) async fn fill_ref(
        &self,
        binding: &PhoneBinding,
        ref_id: &str,
        snapshot_id: Option<SnapshotId>,
        text: &str,
    ) -> Result<PhoneReply, PhoneError> {
        let resolved_snapshot = snapshot_id
            .clone()
            .or_else(|| self.adapter.shown_snapshot_id(&binding.device_id));
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::Fill {
                    ref_id: ref_id.to_owned(),
                    text: text.to_owned(),
                    snapshot_id,
                },
            )
            .await;
        // Host-side defense-in-depth for #6590: if the sidecar refuses `Fill` with
        // `target_covered` (e.g. an inline attachment chip sits at the composer's center)
        // and we have a safe non-child text point inside the editable ref, focus that safe
        // point first and deliver text via live input.
        if receipt.verdict == CommandVerdict::Refused
            && receipt.effect == ActionEffect::NotSent
            && let Some(sidecar_refusal) = match receipt.error_code.as_deref() {
                Some(
                    code @ ("target_covered"
                    | "occluded_by_higher_window"
                    | "target_obscured_by_ime"),
                ) => Some(code),
                _ => None,
            }
            && let Some(epoch) = binding.control_epoch
            && let Some((x, y)) = self.adapter.safe_fill_focus_point(
                &binding.device_id,
                ref_id,
                resolved_snapshot.as_ref(),
                &receipt.detail,
            )
        {
            self.tap_point_after_cover_recheck(binding, x, y).await?;
            let typed = self
                .adapter
                .send_live_input(
                    &binding.device_id,
                    epoch,
                    LiveInputEvent::Text {
                        text: text.to_owned(),
                    },
                )
                .await
                .map_err(|err| map_adapter_error(&err, Effect::Unknown))?;
            return match typed {
                ActionEffect::Done => Ok(PhoneReply {
                    value: json!({
                        "method": "phone.type",
                        "verdict": "delivered",
                        "refId": ref_id,
                        "screenVerified": false,
                        "focusFallback": {
                            "sidecarRefusal": sidecar_refusal,
                            "x": x,
                            "y": y,
                        },
                    }),
                    effect: Effect::Started,
                    image: None,
                }),
                ActionEffect::NotSent | ActionEffect::Unknown => {
                    Err(unknown_phone_error("fill_focus_fallback_unknown"))
                }
            };
        }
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
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let query = parse_nonempty_str(args, "bundleId", "bundle_id")?;
        let target = self.resolve_open_target(ctx, binding, &query).await?;
        self.open_app(binding, target).await
    }

    pub(super) async fn open_app(
        &self,
        binding: &PhoneBinding,
        target: super::apps::OpenTarget,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let bundle_id = target.bundle_id.clone();
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::OpenApp { bundle_id },
            )
            .await;
        let mut reply = map_receipt(receipt, true)?;
        if let Some(from) = target.resolved_from
            && let Some(obj) = reply.value.as_object_mut()
        {
            obj.insert("bundleId".into(), json!(target.bundle_id));
            obj.insert("resolvedFrom".into(), from);
        }
        Ok(reply)
    }
}
