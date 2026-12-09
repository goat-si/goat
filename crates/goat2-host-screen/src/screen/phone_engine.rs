//! Production Tier-1 [`PhoneEngine`] backed by [`Goat2PhoneAdapter`].

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use goat2_contracts::ThreadId;
use goat2_phone::{
    ActionEffect, CommandReceipt, CommandTarget, CommandVerdict, ControlLockDenied, CoverRecheck,
    DeviceDescriptor, DigitizerEdge, FillSecretMode, Goat2PhoneAdapter, LiveInputEvent,
    PhoneCommand, PhoneError as AdapterError, SecretHandle, SnapshotId, SwipeMotion, SwipeRequest,
    select_preferred_device_id,
};
use serde_json::{Value, json};

use super::{
    DenyAllPhonePolicy, Effect, PhoneAccessDecision, PhoneAccessPolicy, PhoneBinding, PhoneCallCtx,
    PhoneEngine, PhoneError, PhoneMethod, PhoneReadiness, PhoneReply, SafeRefusalCode,
};

/// How long a coordinate tap holds the touch down before lifting it. iOS HID drops a touch whose
/// begin and end arrive back to back as a no-op; this matches a short human tap.
pub(super) const PHONE_TAP_DWELL: std::time::Duration = std::time::Duration::from_millis(80);

#[path = "phone_engine_collab.rs"]
mod collab;
#[path = "phone_engine_wait_auth.rs"]
mod wait_auth;
#[path = "phone_engine_waits.rs"]
mod waits;

/// Production Tier-1 [`PhoneEngine`] backed by [`Goat2PhoneAdapter`].
pub struct Goat2PhoneEngine {
    adapter: Arc<Goat2PhoneAdapter>,
    access_policy: RwLock<Arc<dyn PhoneAccessPolicy>>,
    /// Switch for `phone.fillSecret` with a host secret ref (off by default). It stays off until a
    /// production driver can type a host-resolved value and prove the focused secure field at
    /// delivery, and a ref can be bound to the app it is for (devlog
    /// `2026-12-08-r3-phone-fill-secret.md`). Off, host refs refuse `secret_fill_unsupported` unsent.
    host_secret_fill: bool,
    /// Yield clocks per device: a person's touch or typing pauses agent mutations on that phone.
    collab: crate::screen::collab::LiveCollabBoard,
}

impl std::fmt::Debug for Goat2PhoneEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Goat2PhoneEngine")
            .field("adapter", &self.adapter)
            .finish_non_exhaustive()
    }
}

impl Goat2PhoneEngine {
    /// Constructs a production engine with default iOS, Simulator, Android, and Vision drivers.
    ///
    /// Initializes fail-closed with [`DenyAllPhonePolicy`] until the host attaches its live
    /// [`PhoneAccessPolicy`] via [`Self::attach_access_policy`].
    pub fn new_default() -> Self {
        Self::new(Arc::new(Goat2PhoneAdapter::default()))
    }

    /// Constructs a production engine rooted at the host's `data_dir` so SHA-256-verified
    /// `agent-iphone` sidecar provisioning and auto-install work out of the box.
    ///
    /// Initializes fail-closed with [`DenyAllPhonePolicy`] until the host attaches its live
    /// [`PhoneAccessPolicy`] via [`Self::attach_access_policy`].
    pub fn for_host(data_dir: impl Into<std::path::PathBuf>) -> Self {
        Self::new(Arc::new(Goat2PhoneAdapter::for_host(data_dir)))
    }

    /// Constructs a production engine backed by a shared host-supervised `agent-iphone` daemon
    /// provider so `screen.phone()` and `PhysicalIosService` share one daemon process.
    pub fn for_daemon_provider(provider: Arc<dyn goat2_phone::SidecarDaemonProvider>) -> Self {
        Self::new(Arc::new(Goat2PhoneAdapter::for_daemon_provider(provider)))
    }

    /// Constructs a phone engine wrapping an explicit [`Goat2PhoneAdapter`], fail-closed until
    /// a [`PhoneAccessPolicy`] is attached.
    pub fn new(adapter: Arc<Goat2PhoneAdapter>) -> Self {
        Self::with_access_policy(adapter, Arc::new(DenyAllPhonePolicy))
    }

    /// Constructs a phone engine with an explicit [`Goat2PhoneAdapter`] and [`PhoneAccessPolicy`].
    pub fn with_access_policy(
        adapter: Arc<Goat2PhoneAdapter>,
        policy: Arc<dyn PhoneAccessPolicy>,
    ) -> Self {
        Self {
            adapter,
            access_policy: RwLock::new(policy),
            host_secret_fill: false,
            collab: crate::screen::collab::LiveCollabBoard::default(),
        }
    }

    /// Turns host-secret-ref fills on (see [`Self::host_secret_fill`]'s field docs).
    pub fn with_host_secret_fill(mut self, enabled: bool) -> Self {
        self.host_secret_fill = enabled;
        self
    }

    /// Replaces the active [`PhoneAccessPolicy`].
    pub fn attach_access_policy(&self, policy: Arc<dyn PhoneAccessPolicy>) {
        *self
            .access_policy
            .write()
            .unwrap_or_else(|p| p.into_inner()) = policy;
    }

    fn access_policy(&self) -> Arc<dyn PhoneAccessPolicy> {
        Arc::clone(&self.access_policy.read().unwrap_or_else(|p| p.into_inner()))
    }

    /// Propagates a host-side device pause by revoking control and pausing `device_id`.
    ///
    /// Never triggers unsolicited sidecar provisioning or spawning when no sidecar is active.
    pub async fn sync_device_paused(&self, device_id: &str) {
        if !self.adapter.has_local_device(device_id).await
            && !self.adapter.has_active_sidecar().await
        {
            return;
        }
        let _ = self.adapter.revoke_control(device_id).await;
        let _ = self.adapter.pause(device_id).await;
    }

    /// Propagates a host-side read-only / control-disabled toggle by revoking control.
    ///
    /// Never triggers unsolicited sidecar provisioning or spawning when no sidecar is active.
    pub async fn sync_device_control_disabled(&self, device_id: &str) {
        if !self.adapter.has_local_device(device_id).await
            && !self.adapter.has_active_sidecar().await
        {
            return;
        }
        let _ = self.adapter.revoke_control(device_id).await;
    }

    /// Propagates host device-support disable or shutdown by emergency-stopping all devices.
    pub async fn sync_host_disabled_or_shutdown(&self) {
        let _ = self.adapter.emergency_stop_all().await;
    }

    /// Propagates a host-side device resume by clearing pause/curtain state for `device_id`
    /// without starting an unsolicited sidecar when none is active.
    pub async fn sync_device_resumed(&self, device_id: &str) {
        let _ = self.adapter.resume_device_best_effort(device_id).await;
    }

    /// Propagates a host-side global emergency-stop resume across all managed phone devices.
    pub async fn sync_resume_all(&self) -> Value {
        match self.adapter.resume_all().await {
            Ok(resumed_devices) => json!({
                "resumed": true,
                "resumedDevices": resumed_devices,
            }),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "phone resume_all completed with partial failure"
                );
                json!({
                    "resumed": false,
                })
            }
        }
    }

    /// Returns true while global emergency stop or global privacy curtain is active.
    pub fn is_emergency_stopped(&self) -> bool {
        self.adapter.is_emergency_stopped()
    }

    /// Returns true while `device_id` is stopped/curtained by emergency stop or pause.
    pub fn is_device_stopped(&self, device_id: &str) -> bool {
        self.adapter.is_device_stopped(device_id)
    }

    /// Returns the wrapped [`Goat2PhoneAdapter`].
    pub fn adapter(&self) -> &Arc<Goat2PhoneAdapter> {
        &self.adapter
    }

    async fn require_readiness(&self, thread: &ThreadId) -> Result<(), PhoneError> {
        match self.access_policy().check_readiness(thread).await {
            PhoneReadiness::Ready => Ok(()),
            PhoneReadiness::NotReady { code, next_step } => {
                Err(PhoneError::not_sent(code, next_step))
            }
        }
    }

    async fn require_mutation(&self, thread: &ThreadId, device_id: &str) -> Result<(), PhoneError> {
        match self.access_policy().check_mutation(thread, device_id).await {
            PhoneAccessDecision::Allowed => Ok(()),
            PhoneAccessDecision::Denied { code, next_step } => {
                Err(PhoneError::not_sent(code, next_step))
            }
        }
    }

    fn require_binding<'a>(&self, ctx: &'a PhoneCallCtx) -> Result<&'a PhoneBinding, PhoneError> {
        let binding = ctx.binding.as_ref().ok_or_else(|| {
            PhoneError::new(
                "stale_reference",
                "Phone target is not bound in this cell.",
                Effect::NotSent,
            )
            .with_next_step("Call screen.phone() to bind a phone device first.")
        })?;
        // A phone of another machine never runs here, even under a same-named local device id.
        if binding.host.is_some() {
            return Err(remote_binding_refused());
        }
        Ok(binding)
    }

    fn check_privacy_curtain(&self, device_id: &str) -> Result<(), PhoneError> {
        if self.adapter.privacy_curtain().is_active(device_id) {
            return Err(privacy_curtain_error());
        }
        Ok(())
    }

    fn check_explicit_privacy_curtain(&self, device_id: &str) -> Result<(), PhoneError> {
        let curtain = self.adapter.privacy_curtain();
        if curtain.is_global_curtain() || curtain.active_hold_count(device_id) > 0 {
            return Err(privacy_curtain_error());
        }
        Ok(())
    }

    fn command_target(binding: &PhoneBinding) -> CommandTarget {
        match binding.control_epoch {
            Some(epoch) => CommandTarget::with_epoch(&binding.device_id, epoch),
            None => CommandTarget::new(&binding.device_id),
        }
    }

    async fn handle_bind(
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
                Err(err) => return Err(map_adapter_error(&err, Effect::NotSent)),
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
                    .map_err(|err| map_adapter_error(&err, Effect::NotSent))?;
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
                        return Err(PhoneError::new(
                            "device_not_found",
                            "Requested phone device is not connected.",
                            Effect::NotSent,
                        )
                        .with_next_step(
                            "Connect or boot the phone device and retry screen.phone().",
                        )
                        .with_raw_code(SafeRefusalCode::parse_or_unknown("device_not_found")));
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

    async fn handle_observe(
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
                device_id = %binding.device_id,
                error = %err,
                "failed to clear phone session taint after clean observation"
            );
        }

        // Check full element list and privacy curtain before maxElements or byte truncation can
        // hide a secure element, and always strip raw screenshotBase64 from the JSON payload.
        super::observe_image::attach_observe_image(
            &mut reply,
            include_image,
            curtain_before,
            curtain_after,
            ctx.limits.image_bytes,
        )?;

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
        super::observe_image::fit_observe_elements(
            &mut reply.value,
            max_elements,
            ctx.limits.return_bytes as usize,
        );
        Ok(reply)
    }

    async fn handle_tap(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        if let (Some(x), Some(y)) = (
            args.get("x").and_then(Value::as_f64),
            args.get("y").and_then(Value::as_f64),
        ) {
            return self.tap_point(binding, x, y).await;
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

    /// Taps the point `(x, y)` with a touch begin, a short dwell and a touch end.
    async fn tap_point(
        &self,
        binding: &PhoneBinding,
        x: f64,
        y: f64,
    ) -> Result<PhoneReply, PhoneError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(invalid_arg("Tap coordinates must be finite numbers."));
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

    async fn handle_type(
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

    async fn handle_swipe(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let start_x = args
            .get("startX")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric startX."))?;
        let start_y = args
            .get("startY")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric startY."))?;
        let end_x = args
            .get("endX")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric endX."))?;
        let end_y = args
            .get("endY")
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("swipe requires numeric endY."))?;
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

    async fn handle_press(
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

    async fn handle_open_app(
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

    async fn handle_fill_secret(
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
        let mode = match args.get("mode").and_then(Value::as_str) {
            None | Some("keypad") => FillSecretMode::Keypad,
            Some("ax_press") => FillSecretMode::AxPress,
            Some("text") => FillSecretMode::Text,
            Some(_) => {
                return Err(invalid_arg(
                    "fillSecret mode must be 'keypad', 'ax_press', or 'text'.",
                ));
            }
        };
        let snapshot_id = parse_optional_snapshot_id(args)?;
        let command = PhoneCommand::FillSecret {
            handle,
            mode,
            snapshot_id,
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
        let reply: std::sync::Mutex<Option<Result<PhoneReply, PhoneError>>> =
            std::sync::Mutex::new(None);
        let outcome = secrets
            .use_device_secret(&secret_ref, &ctx.thread, |value| {
                let reply_slot = &reply;
                let secret_ref = &secret_ref;
                async move {
                    let Ok(value) = typeable_secret(value.expose()) else {
                        *reply_slot.lock().unwrap() = Some(Err(refusal("invalid_argument")));
                        return Ok::<_, std::convert::Infallible>(
                            crate::secrets::LoginDelivery::None,
                        );
                    };
                    let provider = Arc::new(HostSecretRefProvider {
                        secret_ref: secret_ref.clone(),
                        value: std::sync::Mutex::new(Some(value)),
                    });
                    let receipt = self
                        .adapter
                        .act_with_secret_provider(Self::command_target(binding), command, provider)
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
            })
            .await;
        if let Some(reply) = reply.into_inner().unwrap() {
            return reply;
        }
        use goat2_contracts::SecretRequestFailureReason as R;
        match outcome {
            Err(crate::secrets::UseError::Secret(err)) => Err(refusal(match err.reason {
                R::OriginBound | R::LoginRef | R::CardRef => "secret_scope_mismatch",
                R::RefUnavailable | R::RefExpired | R::InvalidRef => "secret_not_found",
                _ => "secret_unavailable",
            })),
            // The fill closure always records its reply before returning.
            Ok(_) | Err(crate::secrets::UseError::Fill(_)) => Err(refusal("secret_unavailable")),
        }
    }

    async fn handle_claim_control(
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

    async fn handle_release_control(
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

#[async_trait]
impl PhoneEngine for Goat2PhoneEngine {
    async fn readiness(&self, thread: &ThreadId) -> PhoneReadiness {
        self.access_policy().check_readiness(thread).await
    }

    async fn call(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        match method {
            PhoneMethod::PhoneBind => {
                self.require_readiness(&ctx.thread).await?;
                self.handle_bind(&ctx, &args).await
            }
            PhoneMethod::PhoneDescribe => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                let mut summary = self
                    .adapter
                    .describe_summary(Some(&binding.device_id))
                    .await;
                let decision = self
                    .access_policy()
                    .check_mutation(&ctx.thread, &binding.device_id)
                    .await;
                reconcile_describe_summary(
                    &mut summary,
                    &binding.device_id,
                    &decision,
                    self.is_emergency_stopped(),
                    self.is_device_stopped(&binding.device_id),
                );
                let collab = self.collab_state(
                    &binding.device_id,
                    matches!(decision, PhoneAccessDecision::Denied { .. }),
                );
                if let Some(obj) = summary.as_object_mut() {
                    obj.insert("collabState".into(), json!(collab.as_str()));
                }
                Ok(PhoneReply {
                    value: summary,
                    effect: Effect::NotSent,
                    image: None,
                })
            }
            PhoneMethod::PhoneObserve => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                let reply = self.handle_observe(&ctx, binding, &args).await?;
                self.collab_observed(&binding.device_id);
                Ok(reply)
            }
            PhoneMethod::PhoneTap => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.handle_tap(binding, &args).await
            }
            PhoneMethod::PhoneType => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.handle_type(binding, &args).await
            }
            PhoneMethod::PhoneSwipe => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.handle_swipe(binding, &args).await
            }
            PhoneMethod::PhonePress => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.handle_press(binding, &args).await
            }
            PhoneMethod::PhoneOpenApp => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.handle_open_app(binding, &args).await
            }
            PhoneMethod::PhoneFillSecret => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.handle_fill_secret(&ctx, binding, &args).await
            }
            PhoneMethod::PhoneClaimControl => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.handle_claim_control(&ctx, binding, &args).await
            }
            PhoneMethod::PhoneReleaseControl => {
                let binding = self.require_binding(&ctx)?;
                self.handle_release_control(&ctx, binding).await
            }
            PhoneMethod::PhonePressKey => {
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.require_collab(&binding.device_id)?;
                self.handle_press_key(binding, &args).await
            }
            PhoneMethod::PhoneWaitFor | PhoneMethod::PhoneWaitGone => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                self.handle_wait_text(&ctx, binding, &args, method == PhoneMethod::PhoneWaitFor)
                    .await
            }
            PhoneMethod::PhoneWaitStable => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                self.handle_wait_stable(&ctx, binding, &args).await
            }
            PhoneMethod::PhoneReleaseHid => {
                let binding = self.require_binding(&ctx)?;
                self.handle_release_hid(binding).await
            }
            PhoneMethod::PhoneWaitAuth => {
                self.require_readiness(&ctx.thread).await?;
                let binding = self.require_binding(&ctx)?;
                self.require_mutation(&ctx.thread, &binding.device_id)
                    .await?;
                self.handle_wait_auth(&ctx, binding, &args).await
            }
            PhoneMethod::PhoneEmergencyStop => {
                let stop_all = match args.get("all") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(flag)) => *flag,
                    Some(_) => {
                        return Err(invalid_arg(
                            "phone.emergencyStop({ all }) requires a boolean all flag.",
                        ));
                    }
                };
                let report = if stop_all {
                    let mut report = self.emergency_stop_all().await;
                    if let Some(obj) = report.as_object_mut() {
                        obj.insert("scope".into(), json!("all"));
                    }
                    report
                } else if let Some(binding) = ctx.binding.as_ref() {
                    let mut report = serde_json::to_value(
                        self.adapter.emergency_stop_device(&binding.device_id).await,
                    )
                    .unwrap_or_else(|_| json!({ "privacyCurtainActive": true }));
                    if let Some(obj) = report.as_object_mut() {
                        obj.insert("deviceId".into(), json!(binding.device_id));
                        obj.insert("scope".into(), json!("device"));
                    }
                    report
                } else {
                    let mut report = self.emergency_stop_all().await;
                    if let Some(obj) = report.as_object_mut() {
                        obj.insert("scope".into(), json!("all"));
                    }
                    report
                };
                Ok(PhoneReply {
                    value: report,
                    effect: Effect::Started,
                    image: None,
                })
            }
        }
    }

    async fn emergency_stop_all(&self) -> Value {
        let report = self.adapter.emergency_stop_all().await;
        serde_json::to_value(report).unwrap_or_else(|_| json!({ "privacyCurtainActive": true }))
    }

    fn attach_access_policy(&self, policy: Arc<dyn PhoneAccessPolicy>) {
        Goat2PhoneEngine::attach_access_policy(self, policy);
    }

    async fn pause_device(&self, device_id: &str) {
        self.sync_device_paused(device_id).await;
    }

    async fn resume_device(&self, device_id: &str) {
        self.sync_device_resumed(device_id).await;
    }

    async fn resume_all(&self) -> Value {
        self.sync_resume_all().await
    }

    fn is_emergency_stopped(&self) -> bool {
        Goat2PhoneEngine::is_emergency_stopped(self)
    }

    fn is_device_stopped(&self, device_id: &str) -> bool {
        Goat2PhoneEngine::is_device_stopped(self, device_id)
    }

    fn note_human_input(
        &self,
        device_id: &str,
        kind: crate::screen::collab::HumanInputKind,
    ) -> bool {
        self.collab_note_human_input(device_id, kind)
    }

    async fn revoke_device_control(&self, device_id: &str) {
        self.sync_device_control_disabled(device_id).await;
    }

    async fn control_lease(&self, device_id: &str) -> Option<super::PhoneControlLease> {
        self.adapter
            .lock_state(device_id)
            .await
            .map(|lock| super::PhoneControlLease {
                owner: lock.owner,
                control_epoch: lock.control_epoch,
            })
    }
}

fn invalid_arg(message: &'static str) -> PhoneError {
    PhoneError::new("invalid_argument", message, Effect::NotSent)
}

/// This engine drives only this host's phones; `screen.phone({ host })` goes through the host's
/// [super::RoutingPhoneEngine].
fn remote_binding_refused() -> PhoneError {
    PhoneError::not_sent(
        "remote_phone_unavailable",
        "This host cannot reach phones on other machines here; nothing was sent.",
    )
}

fn privacy_curtain_error() -> PhoneError {
    let token = SafeRefusalCode::parse_or_unknown("privacy_curtain_active");
    PhoneError::new(
        "privacy_curtain_active",
        "Privacy curtain is active; phone operation was refused before sending.",
        Effect::NotSent,
    )
    .with_next_step("Wait for the privacy curtain to clear before observing or acting.")
    .with_raw_code(token.clone())
    .with_detail(token)
}

fn current_unix_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_secret_handle_arg(args: &Value) -> Result<String, PhoneError> {
    let mut found: Option<String> = None;
    for key in ["handle", "secretRef", "secret_ref"] {
        let Some(candidate) = args.get(key) else {
            continue;
        };
        if candidate.is_null() {
            continue;
        }
        let s = candidate
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid_arg("Secret handle must be a nonempty string."))?;
        if let Some(prev) = &found
            && prev != s
        {
            return Err(invalid_arg(
                "Pass either handle or secretRef, not conflicting values.",
            ));
        }
        found = Some(s.to_owned());
    }
    let handle =
        found.ok_or_else(|| invalid_arg("Required string argument is missing or empty."))?;
    let looks_like_element_ref = handle
        .strip_prefix("@e")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    if looks_like_element_ref {
        return Err(invalid_arg(
            "phone.fillSecret requires a secret handle or secretRef, not an @eN element ref.",
        ));
    }
    Ok(handle)
}

fn parse_phone_ref_and_snapshot(args: &Value) -> Result<(String, Option<SnapshotId>), PhoneError> {
    let nested = args.get("elementRef").or_else(|| args.get("element_ref"));
    let mut found: Option<String> = None;
    for candidate in [
        args.get("ref"),
        args.get("refId"),
        args.get("ref_id"),
        nested.and_then(|n| n.get("ref")),
        nested.and_then(|n| n.get("refId")),
        nested.and_then(|n| n.get("ref_id")),
    ]
    .into_iter()
    .flatten()
    {
        if candidate.is_null() {
            continue;
        }
        let s = candidate
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid_arg("Phone element ref/refId must be a nonempty string."))?;
        if let Some(prev) = &found
            && prev != s
        {
            return Err(invalid_arg(
                "Pass either ref or refId, not conflicting values.",
            ));
        }
        found = Some(s.to_owned());
    }
    let ref_id =
        found.ok_or_else(|| invalid_arg("Required string argument is missing or empty."))?;
    let valid_ref = ref_id
        .strip_prefix("@e")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    if !valid_ref {
        return Err(invalid_arg(
            "Phone element target ref/refId must match @e<digits>.",
        ));
    }
    let snapshot_id = match parse_optional_snapshot_id(args)? {
        Some(snap) => Some(snap),
        None => match nested {
            Some(n) => parse_optional_snapshot_id(n)?,
            None => None,
        },
    };
    Ok((ref_id, snapshot_id))
}

fn parse_nonempty_str(args: &Value, primary: &str, fallback: &str) -> Result<String, PhoneError> {
    args.get(primary)
        .or_else(|| args.get(fallback))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid_arg("Required string argument is missing or empty."))
}

fn parse_optional_snapshot_id(args: &Value) -> Result<Option<SnapshotId>, PhoneError> {
    match args.get("snapshotId").or_else(|| args.get("snapshot_id")) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => SnapshotId::new(s.clone())
            .map(Some)
            .map_err(|_| invalid_arg("snapshotId must not be empty.")),
        Some(_) => Err(invalid_arg("snapshotId must be a string.")),
    }
}

fn unknown_phone_error(raw: &str) -> PhoneError {
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(
        "unknown_outcome",
        "Phone action outcome is unverifiable; physical input may have committed.",
        Effect::Unknown,
    )
    .with_next_step("Observe the phone in a new cell and clear taint before retrying.")
    .with_raw_code(token.clone())
    .with_detail(token)
}

fn map_receipt(receipt: CommandReceipt, is_effecting: bool) -> Result<PhoneReply, PhoneError> {
    match (receipt.verdict, receipt.effect) {
        (CommandVerdict::Confirmed, ActionEffect::Done) => Ok(PhoneReply {
            value: receipt.detail,
            effect: if is_effecting {
                Effect::Started
            } else {
                Effect::NotSent
            },
            image: None,
        }),
        (CommandVerdict::Unverifiable, _) | (_, ActionEffect::Unknown) => {
            let raw = receipt.error_code.as_deref().unwrap_or("unknown_outcome");
            Err(unknown_phone_error(raw))
        }
        (CommandVerdict::Refused, ActionEffect::NotSent)
        | (CommandVerdict::Confirmed, ActionEffect::NotSent) => {
            let raw_str = receipt.error_code.as_deref().unwrap_or("phone_refused");
            let (code, message, next_step) = static_refusal_info(raw_str);
            let token = SafeRefusalCode::parse_or_unknown(raw_str);
            Err(PhoneError::new(code, message, Effect::NotSent)
                .with_next_step(next_step)
                .with_raw_code(token.clone())
                .with_detail(token))
        }
        (CommandVerdict::Refused, ActionEffect::Done) => {
            Err(unknown_phone_error("refused_after_done"))
        }
    }
}

fn static_refusal_info(raw_code: &str) -> (&'static str, &'static str, &'static str) {
    match raw_code {
        "credential_unavailable" | "secret_not_found" | "secret_unavailable" => (
            "credential_unavailable",
            "The secret ref is unknown, expired, already used, from another project, or its store is unavailable; nothing was sent.",
            "Ask the person for the credential again with goat_handoff_create.",
        ),
        "secret_scope_mismatch" => (
            "secret_scope_mismatch",
            "This secret ref is bound to a website sign-in, login or card and cannot be typed on a phone; nothing was sent.",
            "Ask the person for a credential meant for this app with goat_handoff_create.",
        ),
        "device_locked" => (
            "device_locked",
            "The phone is locked or its lock state is unknown; host secrets are typed only on an unlocked phone. Nothing was sent.",
            "Ask the person to unlock the phone, then call phone.observe() and retry.",
        ),
        "secret_destination_refused" => (
            "secret_destination_refused",
            "The foreground app is a web browser or unknown; host secrets are typed only into a known app. Nothing was sent.",
            "Use tab.fillSecret for websites, or ask the person to enter it on the phone.",
        ),
        "secret_fill_unsupported" => (
            "secret_fill_unsupported",
            "This phone's driver cannot take a host secret yet; nothing was sent.",
            "Ask the person to enter the credential on the phone with goat_handoff_create.",
        ),
        "privacy_curtain_active" => (
            "privacy_curtain_active",
            "Privacy curtain is active; phone action was refused before sending.",
            "Wait for the privacy curtain to clear.",
        ),
        "stale_control_epoch" => (
            "stale_control_epoch",
            "Phone control epoch is stale; another controller or pause preempted this lease.",
            "Re-claim phone control before acting again.",
        ),
        "control_locked" | "missing_control_epoch" => (
            "control_locked",
            "Phone is read-only; claim control before mutating.",
            "Call phone.claimControl() before mutating.",
        ),
        "control_paused" | "device_paused" => (
            "control_paused",
            "Phone is paused after human takeover or emergency stop.",
            "Resume the device and re-claim control.",
        ),
        "emergency_stopped" => (
            "emergency_stopped",
            "Phone emergency stop is active.",
            "Resume from emergency stop and re-claim control.",
        ),
        "tainted_session" => (
            "tainted_session",
            "Phone session is tainted after an unverifiable action.",
            "Observe the phone and clear taint before acting.",
        ),
        "stale_snapshot" | "no_active_snapshot" | "element_not_found" | "stale_reference" => (
            "stale_reference",
            "Phone element or snapshot reference is stale.",
            "Call phone.observe() to refresh element references.",
        ),
        "wait_auth_pending" => (
            "wait_auth_pending",
            "Human authentication handoff is pending on this phone.",
            "Complete human authentication before acting.",
        ),
        "wait_auth_timeout" => (
            "wait_auth_timeout",
            "The person did not finish unlocking or authenticating on the phone in time. GOAT sent no input and has closed the handoff.",
            "Ask the person to unlock the phone, then call phone.waitAuth() again or phone.observe().",
        ),
        "wait_auth_unverified" => (
            "wait_auth_unverified",
            "The phone never showed a lock screen or secure prompt, so GOAT could not watch a person authenticate. GOAT sent no input and has closed the handoff.",
            "Call phone.observe(); use phone.waitAuth() only while the phone is locked or shows a passcode or password prompt.",
        ),
        "wait_auth_expired"
        | "wait_auth_not_pending"
        | "wait_auth_invalid_token"
        | "wait_auth_token_reused"
        | "wait_auth_intent_mismatch" => (
            "wait_auth_expired",
            "The authentication handoff ended before GOAT could resume it. GOAT sent no input.",
            "Call phone.observe() to check the phone, then call phone.waitAuth() again if it is still locked.",
        ),
        "incoming_call_active" => (
            "incoming_call_active",
            "Incoming call overlay detected; phone action refused.",
            "Wait until the incoming call ends.",
        ),
        "no_secure_target_detected" => (
            "no_secure_target_detected",
            "No secure field or keypad detected for secret fill.",
            "Observe a secure field or lockscreen keypad first.",
        ),
        "phone_unavailable" => (
            "phone_unavailable",
            "Phone automation sidecar is not provisioned or unavailable on this host.",
            "Install or bundle the agent-iphone sidecar (or enable GOAT2_PHONE_AUTO_INSTALL=1) and retry screen.phone().",
        ),
        "device_not_found" => (
            "device_not_found",
            "Phone device was not found.",
            "Verify the device is connected and re-bind.",
        ),
        "invalid_argument" => (
            "invalid_argument",
            "Invalid phone command argument.",
            "Check argument types and ranges.",
        ),
        "launch_rejected" => (
            "launch_rejected",
            "The requested application could not be launched on this phone; nothing was sent.",
            "Verify the app bundle or package identifier is installed and launchable, then retry.",
        ),
        "policy_denied" => (
            "policy_denied",
            "Phone action denied by policy guard.",
            "Check device policy constraints.",
        ),
        "wait_timeout" => (
            "wait_timeout",
            "The phone wait ran out of time; a wait sends no input, so nothing was sent.",
            "Call phone.observe() to see the screen, then wait again or act.",
        ),
        "wait_inconclusive" => (
            "wait_inconclusive",
            "The phone screen could not be read completely (locked, secure, curtained or unreadable), so it cannot show the text is gone; nothing was sent.",
            "Call phone.observe() and check the lock and privacy state before waiting again.",
        ),
        "wait_unverified" => (
            "wait_unverified",
            "The phone wait could not confirm its result; a wait sends no input, so nothing was sent.",
            "Call phone.observe() and wait again.",
        ),
        "deadline_exceeded" => (
            "deadline_exceeded",
            "Too little time is left in this cell to wait on the phone; nothing was sent.",
            "Wait in a new cell, which starts with a fresh time budget.",
        ),
        _ => (
            "phone_refused",
            "Phone command was refused before sending.",
            "Observe the phone state and retry with a valid action.",
        ),
    }
}

fn map_lock_denied(denied: ControlLockDenied) -> PhoneError {
    let raw = denied.error_code();
    let (code, message, next_step) = static_refusal_info(raw);
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

fn refusal(raw: &str) -> PhoneError {
    let (code, message, next_step) = static_refusal_info(raw);
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

/// One call's view of a host secret ref the vault reserved for this fill: resolves only that ref,
/// at most once, and keeps its error texts fixed. The vault already refused website-bound, login
/// and card refs and settles the ref from the call's receipt.
struct HostSecretRefProvider {
    secret_ref: crate::secrets::SecretRef,
    value: std::sync::Mutex<Option<goat2_phone::SecretValue>>,
}

/// What a device fill accepts: 1..=8192 characters with no control characters.
fn typeable_secret(raw: &str) -> Result<goat2_phone::SecretValue, ()> {
    let ok = !raw.is_empty() && raw.chars().count() <= 8192 && !raw.chars().any(char::is_control);
    ok.then(|| goat2_phone::SecretValue::new(raw.to_owned()))
        .ok_or(())
}

#[async_trait]
impl goat2_phone::SecretProvider for HostSecretRefProvider {
    fn provider_id(&self) -> &'static str {
        "host_secret_requests"
    }

    fn requires_unlocked_device(&self) -> bool {
        true
    }

    async fn list_aliases(&self) -> Result<Vec<goat2_phone::SecretAliasMeta>, AdapterError> {
        Ok(Vec::new())
    }

    async fn resolve(
        &self,
        handle: &SecretHandle,
        _scope: &goat2_phone::SecretAccessScope,
    ) -> Result<goat2_phone::SecretValue, AdapterError> {
        if handle.as_str() != self.secret_ref.as_str() {
            return Err(AdapterError::SecretNotFound(
                "credential unavailable".to_owned(),
            ));
        }
        self.value
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .ok_or_else(|| AdapterError::SecretNotFound("credential unavailable".to_owned()))
    }
}

fn is_paused_denial_code(code: &str) -> bool {
    matches!(
        code,
        "device_paused" | "control_paused" | "computer_use_emergency_stopped"
    )
}

fn reconcile_describe_summary(
    summary: &mut Value,
    device_id: &str,
    decision: &PhoneAccessDecision,
    engine_emergency_stopped: bool,
    device_stopped: bool,
) {
    let denied_code = match decision {
        PhoneAccessDecision::Allowed => None,
        PhoneAccessDecision::Denied { code, .. } => Some(*code),
    };
    let force_estop =
        engine_emergency_stopped || denied_code == Some("computer_use_emergency_stopped");
    let force_paused = device_stopped || denied_code.is_some_and(is_paused_denial_code);
    let clamp_control = denied_code.is_some() || force_paused;

    if force_estop && let Some(obj) = summary.as_object_mut() {
        obj.insert("emergencyStopped".into(), json!(true));
    }
    if !clamp_control {
        return;
    }
    let clamp_entry = |entry: &mut Value| {
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("allowControl".into(), json!(false));
            obj.insert("owner".into(), Value::Null);
            if force_paused {
                obj.insert("paused".into(), json!(true));
            }
        }
    };
    if let Some(locks) = summary.get_mut("locks") {
        match locks {
            Value::Array(items) => {
                for item in items.iter_mut() {
                    let matches_device = item
                        .get("deviceId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| id.eq_ignore_ascii_case(device_id));
                    if matches_device {
                        clamp_entry(item);
                    }
                }
            }
            Value::Object(map) => {
                for (key, entry) in map.iter_mut() {
                    if key.eq_ignore_ascii_case(device_id) {
                        clamp_entry(entry);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(lock) = summary.get_mut("lock") {
        clamp_entry(lock);
    }
}

fn find_device_match<'a>(
    devices: &'a [DeviceDescriptor],
    requested: &str,
) -> Option<&'a DeviceDescriptor> {
    devices
        .iter()
        .find(|d| d.device_id == requested)
        .or_else(|| {
            devices
                .iter()
                .find(|d| d.device_id.eq_ignore_ascii_case(requested))
        })
        .or_else(|| {
            let mut matches = devices.iter().filter(|d| {
                d.platform == goat2_phone::Platform::AndroidEmulator
                    && d.name.eq_ignore_ascii_case(requested)
            });
            let first = matches.next()?;
            if matches.next().is_some() {
                None
            } else {
                Some(first)
            }
        })
}

fn map_discovery_error(_err: &str) -> PhoneError {
    let (code, message, next_step) = static_refusal_info("phone_unavailable");
    let token = SafeRefusalCode::parse_or_unknown("phone_unavailable");
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

fn map_adapter_error(err: &AdapterError, default_effect: Effect) -> PhoneError {
    let raw = match err {
        AdapterError::StaleControlEpoch { .. } => "stale_control_epoch",
        AdapterError::ControlLocked(_) => "control_locked",
        AdapterError::TaintedSession { .. } => "tainted_session",
        AdapterError::StaleSnapshot { .. } => "stale_snapshot",
        AdapterError::PolicyDenied { code, .. } if code == "launch_rejected" => "launch_rejected",
        AdapterError::PolicyDenied { .. } => "policy_denied",
        AdapterError::DeviceNotFound(_) => "device_not_found",
        AdapterError::InvalidArgument(_) => "invalid_argument",
        AdapterError::Unimplemented(_) => "phone_unavailable",
        AdapterError::Transport(_) => return unknown_phone_error("transport_error"),
        _ => "phone_refused",
    };
    let (code, message, next_step) = static_refusal_info(raw);
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(code, message, default_effect)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}
