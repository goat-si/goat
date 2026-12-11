//! Device state, observations and safety checks.

use super::*;

impl Goat2PhoneAdapter {
    /// Returns `true` when global emergency stop / global privacy curtain is active.
    pub fn is_emergency_stopped(&self) -> bool {
        self.privacy_curtain.is_global_curtain()
    }

    /// Returns `true` when `device_id` is currently curtained or stopped by an emergency stop.
    pub fn is_device_stopped(&self, device_id: &str) -> bool {
        if self.privacy_curtain.is_global_curtain() || self.privacy_curtain.is_active(device_id) {
            return true;
        }
        self.sidecar_stopped_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|id| id.eq_ignore_ascii_case(device_id))
    }

    /// Returns the current [`ControlLockState`] for `device_id`.
    pub async fn lock_state(&self, device_id: &str) -> Option<ControlLockState> {
        if self.use_sidecar_for(device_id).await {
            return self.sidecar.lock_state(device_id).await.ok();
        }
        self.engine.lock_state(device_id).await
    }

    pub(super) fn is_adapter_tainted(&self, device_id: &str) -> bool {
        self.adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(device_id)
    }

    pub(super) fn mark_adapter_tainted(&self, device_id: &str) {
        let snap = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .and_then(|o| o.snapshot_id.clone());
        self.adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned(), snap);
    }

    /// Returns whether `device_id` is tainted after an [`ActionEffect::Unknown`].
    pub async fn is_tainted(&self, device_id: &str) -> Result<bool, PhoneError> {
        if !self.engine.has_local_device(device_id).await {
            return Ok(self.is_adapter_tainted(device_id));
        }
        let engine_tainted = self.engine.is_tainted(device_id).await?;
        Ok(engine_tainted || self.is_adapter_tainted(device_id))
    }

    /// Snapshot id of the latest observation of `device_id` this adapter holds.
    pub fn cached_snapshot_id(&self, device_id: &str) -> Option<SnapshotId> {
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .and_then(|o| o.snapshot_id.clone())
    }

    /// Rechecks a ref tap the sidecar refused with `target_covered` (issue #4777) on the cached
    /// observation, which must be the snapshot `expected` the tap was resolved against.
    /// [`CoverRecheck::Clear`] only when the refusal's `detail` names a same-window overlap, that
    /// snapshot is complete, the phone was unlocked with no secure screen, no privacy curtain or
    /// taint is active, and nothing over the target's center is a real occluder; every other case
    /// keeps the refusal.
    pub fn recheck_covered_ref_tap(
        &self,
        device_id: &str,
        ref_id: &str,
        expected: Option<&SnapshotId>,
        refusal_detail: &Value,
    ) -> CoverRecheck {
        if !crate::cover::is_same_layer_cover_refusal(refusal_detail) {
            return CoverRecheck::Unknown("not_a_same_layer_cover_refusal");
        }
        if self.is_adapter_tainted(device_id) {
            return CoverRecheck::Unknown("tainted_session");
        }
        if self.privacy_curtain.is_active(device_id) {
            return CoverRecheck::Unknown("privacy_curtain_active");
        }
        let cache = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
        let Some(observed) = cache.get(device_id) else {
            return CoverRecheck::Unknown("no_observation");
        };
        if expected.is_none() || observed.snapshot_id.as_ref() != expected {
            return CoverRecheck::Unknown("snapshot_mismatch");
        }
        if observed.locked == Some(true) || observed.secure_screen_detected {
            return CoverRecheck::Unknown("locked_or_secure_screen");
        }
        let Some(elements) = observed.cover_elements.clone() else {
            return CoverRecheck::Unknown("tree_incomplete");
        };
        drop(cache);
        crate::cover::recheck_ref_tap_cover(&elements, ref_id)
    }

    /// Clears session taint only when presented with a fresh post-taint [`SnapshotId`].
    pub async fn clear_taint(
        &self,
        device_id: &str,
        observed_snapshot_id: &SnapshotId,
    ) -> Result<(), PhoneError> {
        {
            let tainted = self
                .adapter_tainted
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(tainted_at) = tainted.get(device_id)
                && tainted_at.as_ref() == Some(observed_snapshot_id)
            {
                return Err(PhoneError::StaleSnapshot {
                    expected: "fresh post-taint observation snapshot".to_owned(),
                    got: observed_snapshot_id.as_str().to_owned(),
                });
            }
        }
        if self.use_sidecar_for(device_id).await {
            if self.has_active_sidecar().await {
                self.sidecar
                    .clear_taint(device_id, observed_snapshot_id)
                    .await?;
            }
        } else if self.engine.has_local_device(device_id).await {
            self.engine
                .clear_taint(device_id, observed_snapshot_id)
                .await?;
        }
        self.adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(device_id);
        Ok(())
    }

    /// Scoped emergency stop for a single `device_id` (SIM-13): raises only that device's
    /// privacy curtain and pauses/releases HID on `device_id` without affecting other devices.
    pub async fn emergency_stop_device(&self, device_id: &str) -> EmergencyStopReport {
        self.privacy_curtain.set_device_curtain(device_id, true);
        if !self.use_sidecar_for(device_id).await {
            return self.engine.emergency_stop_device_report(device_id).await;
        }
        self.note_sidecar_device(device_id);
        self.sidecar_stopped_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned());
        if self.sidecar.is_attached_socket() || self.sidecar.has_running_child().await {
            match self.sidecar.emergency_stop_device(device_id).await {
                Ok(mut report) => {
                    report.privacy_curtain_active |= self.privacy_curtain.is_active(device_id);
                    return report;
                }
                Err(err) => {
                    return EmergencyStopReport {
                        stopped_devices: 0,
                        elapsed_ms: 0,
                        privacy_curtain_active: self.privacy_curtain.is_active(device_id),
                        errors: vec![crate::guards::EmergencyStopDeviceError {
                            device_id: device_id.to_owned(),
                            error: err.to_string(),
                        }],
                    };
                }
            }
        }
        self.engine.emergency_stop_device_report(device_id).await
    }

    /// Atomically emergency-stops every registered device: bumps epochs, activates the
    /// global Privacy Curtain, releases HID, and stops active streams concurrently.
    pub async fn emergency_stop_all(&self) -> EmergencyStopReport {
        {
            let known: Vec<String> = self
                .known_sidecar_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .cloned()
                .collect();
            let mut stopped = self
                .sidecar_stopped_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for id in known {
                self.privacy_curtain.set_device_curtain(&id, true);
                stopped.insert(id);
            }
        }
        self.privacy_curtain.set_global_curtain(true);
        let mut report = self.engine.emergency_stop_all_report().await;
        if (self.sidecar.is_attached_socket() || self.sidecar.has_running_child().await)
            && let Ok(sidecar_report) = self.sidecar.emergency_stop_all().await
        {
            report.stopped_devices += sidecar_report.stopped_devices;
            report.privacy_curtain_active |= sidecar_report.privacy_curtain_active;
            report.errors.extend(sidecar_report.errors);
        }
        report
    }

    /// Stops active media streams on a single device (or all devices when `None`).
    pub async fn stop_streams(&self, device_id: Option<&str>) -> Result<usize, PhoneError> {
        let mut stopped = match self.engine.stop_streams(device_id).await {
            Ok(n) => n,
            Err(PhoneError::DeviceNotFound(_))
                if device_id.is_some() && self.has_active_sidecar().await =>
            {
                0
            }
            Err(err) => return Err(err),
        };
        if self.has_active_sidecar().await {
            let targets: Vec<String> = match device_id {
                Some(id) => vec![id.to_owned()],
                None => self
                    .known_sidecar_devices
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .cloned()
                    .collect(),
            };
            for id in targets {
                if self.sidecar.stop_video(&id).await.unwrap_or(false) {
                    stopped += 1;
                }
            }
        }
        Ok(stopped)
    }

    /// Opens a host-owned `wait_auth` handoff challenge on `device_id`, releasing HID first.
    pub async fn begin_wait_auth(
        &self,
        device_id: &str,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<WaitAuthIssue, PhoneError> {
        self.engine
            .begin_wait_auth(device_id, reason, timeout_ms)
            .await
    }

    /// Returns the pending [`WaitAuthChallenge`] metadata for `device_id`, if any.
    pub async fn pending_wait_auth(
        &self,
        device_id: &str,
    ) -> Result<Option<WaitAuthChallenge>, PhoneError> {
        if self.use_sidecar_for(device_id).await {
            return Ok(self.sidecar_wait_auth_challenge(device_id));
        }
        self.engine.pending_wait_auth(device_id).await
    }

    /// Verifies and consumes a one-time host `resume_token` bound to `intent_digest`.
    pub async fn resume_wait_auth(
        &self,
        device_id: &str,
        resume_token: &str,
        intent_digest: &str,
    ) -> CommandReceipt {
        if let Some(receipt) = self.resume_sidecar_wait_auth(device_id, resume_token, intent_digest)
        {
            return receipt;
        }
        self.engine
            .resume_wait_auth(device_id, resume_token, intent_digest)
            .await
    }

    /// Captures a fresh observation with secure-screen scrubbing and Privacy Curtain enforcement.
    ///
    /// The values of `isSecure` elements are cleared on every path (sidecar and in-process), so
    /// a typed password never reaches a caller through `detail.elements`.
    pub async fn observe(&self, target: impl Into<CommandTarget>) -> CommandReceipt {
        self.observe_with_image(target, false).await
    }

    /// Captures a fresh observation, optionally asking the sidecar for an inline PNG screenshot
    /// (`includeImage: true`) subject to caller-side fail-closed privacy checks.
    pub async fn observe_with_image(
        &self,
        target: impl Into<CommandTarget>,
        include_image: bool,
    ) -> CommandReceipt {
        let target = target.into();
        let device_id = target.device_id.clone();
        let mut receipt = if self.use_sidecar_for(&device_id).await {
            self.note_sidecar_device(&device_id);
            match self
                .sidecar
                .observe_with_image(&target, include_image)
                .await
            {
                Ok(r) => r,
                Err(err) => sidecar_error_receipt("phone.observe", &err, false),
            }
        } else {
            self.engine.execute_one(target, PhoneCommand::Observe).await
        };
        crate::protocol::redact_secure_element_values(&mut receipt.detail);
        if receipt.verdict == CommandVerdict::Confirmed {
            let guard = parse_cached_observation(&receipt);
            let fg_bundle = guard.foreground_bundle.clone();
            self.last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(device_id.clone(), guard);
            if let PolicyDecision::Deny { code, reason } =
                self.policy_guard.evaluate(&PolicyContext {
                    device_id: device_id.clone(),
                    platform: Platform::PhysicalIos,
                    foreground_bundle: fg_bundle,
                    allow_control: false,
                    method: "phone.observe".to_owned(),
                    is_mutating: false,
                    secret_handle: None,
                })
            {
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some(code),
                    nothing_sent: true,
                    detail: json!({
                        "method": "phone.observe",
                        "reason": reason,
                        "privacyCurtainActive": true,
                        "elements": [],
                    }),
                };
            }
        }
        receipt
    }

    /// Executes a single [`PhoneCommand`] with full epoch, taint, policy, and secret guards.
    pub async fn act(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
    ) -> CommandReceipt {
        self.act_with(target.into(), command, None).await
    }

    /// [Self::act] for `FillSecret` with a host-held secret: `provider` resolves the handle only
    /// after every engine fence passed. A device served by the sidecar is refused before anything
    /// resolves (`secret_fill_unsupported`): its wire carries a handle it cannot resolve, never a
    /// host-resolved value.
    pub async fn act_with_secret_provider(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
        provider: Arc<dyn SecretProvider>,
    ) -> CommandReceipt {
        self.act_with(target.into(), command, Some(provider)).await
    }

    /// Returns the last observed foreground bundle ID for `device_id`, if any.
    pub fn last_foreground_bundle(&self, device_id: &str) -> Option<String> {
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .and_then(|o| o.foreground_bundle.clone())
    }

    pub(super) async fn sidecar_capabilities(&self) -> SidecarCapabilities {
        if let Some(cached) = *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) {
            return cached;
        }
        match self.sidecar.probe_capabilities().await {
            Ok(caps) => {
                *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = Some(caps);
                caps
            }
            Err(PhoneError::Unimplemented(_)) => {
                let caps = SidecarCapabilities::default();
                *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = Some(caps);
                caps
            }
            Err(_) => SidecarCapabilities::default(),
        }
    }

    pub(super) async fn sidecar_supports_foreground_binding(&self) -> bool {
        self.sidecar_capabilities().await.foreground_binding
    }

    /// Merges live security fields from an internal `background: true` foreground probe into
    /// `last_observed` without overwriting the caller's active `snapshot_id` or `cover_elements`
    /// (and without fabricating a snapshot when no prior caller observation exists).
    fn merge_background_probe_into_cache(
        &self,
        device_id: &str,
        mut probe: CachedObservationGuard,
        allow_fg_update: bool,
    ) {
        let mut cache = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = cache.get_mut(device_id) {
            if allow_fg_update {
                existing.foreground_bundle = probe.foreground_bundle;
            }
            if probe.locked.is_some() {
                existing.locked = probe.locked;
            }
            existing.secure_screen_detected = probe.secure_screen_detected;
            if probe.secure_screen_detected || !probe.secure_boxes.is_empty() {
                existing.secure_boxes = probe.secure_boxes;
            }
            if probe.orientation.is_some() {
                existing.orientation = probe.orientation;
            }
            if probe.os_version.is_some() {
                existing.os_version = probe.os_version;
            }
        } else {
            probe.snapshot_id = None;
            probe.cover_elements = None;
            cache.insert(device_id.to_owned(), probe);
        }
    }

    /// Refreshes live foreground bundle state from the sidecar and evaluates Tier-A `policy_guard`
    /// fail-closed before dispatching any mutating sidecar command (`P1-3`).
    pub(super) async fn verify_sidecar_mutation_foreground(
        &self,
        target: &CommandTarget,
        method: &str,
        open_app_bundle: Option<&str>,
    ) -> Result<Option<String>, CommandReceipt> {
        let device_id = &target.device_id;
        let refused = |code: &str, reason: &str| CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: ActionEffect::NotSent,
            snapshot_id: None,
            error_code: Some(code.to_owned()),
            nothing_sent: true,
            detail: json!({ "method": method, "reason": reason }),
        };
        if let Some(bundle) = open_app_bundle {
            if let PolicyDecision::Deny { code, reason } =
                self.policy_guard.evaluate(&PolicyContext {
                    device_id: device_id.clone(),
                    platform: Platform::PhysicalIos,
                    foreground_bundle: Some(bundle.to_owned()),
                    allow_control: true,
                    method: method.to_owned(),
                    is_mutating: true,
                    secret_handle: None,
                })
            {
                return Err(refused(&code, &reason));
            }
            return Ok(Some(bundle.to_owned()));
        }

        let caps = self.sidecar_capabilities().await;
        if self.require_device_foreground_binding && !caps.foreground_binding {
            return Err(refused(
                "foreground_binding_unsupported",
                "sidecar does not advertise atomic on-device foregroundBinding capability",
            ));
        }

        // Fast path when the sidecar enforces `expectedForegroundBundle` atomically on-device:
        // reuse the caller's last observed foreground/lock/secure state without paying an extra
        // pre-mutation `observe` roundtrip or mutating the sidecar's snapshot ring.
        if caps.foreground_binding {
            let cached = self
                .last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(device_id)
                .cloned();
            if let Some(obs) = cached {
                if obs.locked == Some(true) {
                    return Err(refused(
                        "device_locked",
                        "device locked before mutating action",
                    ));
                }
                if obs.secure_screen_detected {
                    return Err(refused(
                        "secure_screen_detected",
                        "secure screen detected before mutating action",
                    ));
                }
                if obs.locked == Some(false)
                    && let Some(fg) = obs.foreground_bundle
                {
                    if let PolicyDecision::Deny { code, reason } =
                        self.policy_guard.evaluate(&PolicyContext {
                            device_id: device_id.clone(),
                            platform: Platform::PhysicalIos,
                            foreground_bundle: Some(fg.clone()),
                            allow_control: true,
                            method: method.to_owned(),
                            is_mutating: true,
                            secret_handle: None,
                        })
                    {
                        return Err(refused(&code, &reason));
                    }
                    return Ok(Some(fg));
                }
            }
        }

        // Fallback (legacy sidecar without `capabilities.foregroundBinding`, or first mutation
        // before any caller `observe()`): issue a background probe (`background: true`) so
        // internal checks never mint interactive snapshots or evict the caller's `snapshotId`.
        let prev_fg = self.last_foreground_bundle(device_id);
        let fresh_obs = match self.sidecar.observe_background(target).await {
            Ok(r) if r.verdict == CommandVerdict::Confirmed => r,
            Ok(r) => {
                let code = r.error_code.as_deref().unwrap_or("foreground_app_unknown");
                return Err(refused(
                    code,
                    "could not verify live foreground app before mutating",
                ));
            }
            Err(_) => {
                return Err(refused(
                    "foreground_app_unknown",
                    "could not verify live foreground app before mutating",
                ));
            }
        };
        let fresh_guard = parse_cached_observation(&fresh_obs);
        let fresh_fg = fresh_guard.foreground_bundle.clone();
        let fresh_locked = fresh_guard.locked;
        let fresh_secure = fresh_guard.secure_screen_detected;
        let fg_changed = matches!(
            (prev_fg.as_deref(), fresh_fg.as_deref()),
            (Some(prev), Some(curr)) if !prev.eq_ignore_ascii_case(curr)
        );
        self.merge_background_probe_into_cache(device_id, fresh_guard, !fg_changed);

        if fresh_locked == Some(true) {
            return Err(refused(
                "device_locked",
                "device locked before mutating action",
            ));
        }
        if fresh_secure {
            return Err(refused(
                "secure_screen_detected",
                "secure screen detected before mutating action",
            ));
        }
        if let PolicyDecision::Deny { code, reason } = self.policy_guard.evaluate(&PolicyContext {
            device_id: device_id.clone(),
            platform: Platform::PhysicalIos,
            foreground_bundle: fresh_fg.clone(),
            allow_control: true,
            method: method.to_owned(),
            is_mutating: true,
            secret_handle: None,
        }) {
            return Err(refused(&code, &reason));
        }
        if fg_changed {
            return Err(refused(
                "foreground_changed",
                "foreground app changed since last observation; re-observe before acting",
            ));
        }
        Ok(fresh_fg)
    }
}
