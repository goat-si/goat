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

    pub(super) fn record_observed_snapshot(
        &self,
        device_id: &str,
        mut guard: CachedObservationGuard,
        capture_started_gen: u64,
    ) {
        if let Some(platform) = guard.platform {
            self.note_device_platform(device_id, platform);
        }
        guard.generation = capture_started_gen;
        if let Some(snap) = guard.snapshot_id.clone() {
            let mut gens = self
                .observed_snapshot_gens
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let list = gens.entry(device_id.to_owned()).or_default();
            if let Some(existing) = list.iter_mut().find(|(id, _)| *id == snap) {
                existing.1 = capture_started_gen;
            } else {
                if list.len() >= 32 {
                    list.remove(0);
                }
                list.push((snap, capture_started_gen));
            }
        }
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned(), guard);
    }

    pub(super) fn is_adapter_tainted(&self, device_id: &str) -> bool {
        self.adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(device_id)
    }

    pub(crate) fn device_recovery_lock(&self, device_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .device_recovery_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            locks
                .entry(device_id.to_owned())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    // Only `adapter_input_tests` reads it, and lib.rs compiles that module under
    // `all(test, unix)`; a plain `test` gate leaves it dead on Windows test builds.
    #[cfg(all(test, unix))]
    pub(crate) fn has_cached_sidecar_caps(&self) -> bool {
        self.sidecar_caps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub(super) fn mark_adapter_tainted(&self, device_id: &str) {
        let _ = self.mark_adapter_tainted_with_release(device_id, None);
    }

    pub(crate) fn mark_adapter_tainted_with_release(
        &self,
        device_id: &str,
        pending_release: Option<PendingContactRelease>,
    ) -> u64 {
        let taint_id = self.taint_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let new_gen = self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let snap = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .and_then(|o| o.snapshot_id.clone());
        let mut tainted = self
            .adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (mut pending_releases, tainted_at_gen) = match tainted.remove(device_id) {
            Some(prev) => (prev.pending_releases, prev.tainted_at_gen.max(new_gen)),
            None => (Vec::new(), new_gen),
        };
        if let Some(release) = pending_release {
            pending_releases.push(release);
        }
        tainted.insert(
            device_id.to_owned(),
            AdapterTaint {
                taint_id,
                tainted_at_gen,
                snapshot_id: snap,
                pending_releases,
            },
        );
        taint_id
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

    /// Clears session taint only after every pending contact release is confirmed and a fresh
    /// post-taint, post-release [`SnapshotId`] is presented. Serialized per device with mutating
    /// input admission so concurrent recoveries can never send late cancels into new gestures.
    pub async fn clear_taint(
        &self,
        device_id: &str,
        observed_snapshot_id: &SnapshotId,
    ) -> Result<(), PhoneError> {
        let dev_lock = self.device_recovery_lock(device_id);
        let _recovery_guard = dev_lock.lock().await;

        let existing_taint = self
            .adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .cloned();
        let mut clearing_taint_id: Option<u64> = None;
        if let Some(mut taint) = existing_taint {
            if !taint.pending_releases.is_empty() {
                let releases = std::mem::take(&mut taint.pending_releases);
                let mut remaining: Vec<PendingContactRelease> = Vec::new();
                for mut pending in releases {
                    let outcome = loop {
                        if let Some(res) = *pending.status.borrow() {
                            break res;
                        }
                        if pending.status.changed().await.is_err() {
                            break Err(());
                        }
                    };
                    match outcome {
                        Ok(released_gen) => {
                            taint.tainted_at_gen = taint.tainted_at_gen.max(released_gen);
                        }
                        Err(()) => {
                            // Spawned cancel failed or could not run (e.g. dropped outside runtime):
                            // retry TouchCancel synchronously while holding `_recovery_guard`.
                            let cancel = LiveInputEvent::TouchCancel {
                                contact_id: pending.contact_id,
                            };
                            let retry_res = if pending.use_sidecar {
                                self.sidecar
                                    .live_input_with_foreground_bound(
                                        device_id,
                                        pending.control_epoch,
                                        &cancel,
                                        pending.expected_fg.as_deref(),
                                        pending.expected_peer,
                                    )
                                    .await
                            } else {
                                self.engine
                                    .dispatch_live_input(device_id, pending.control_epoch, cancel)
                                    .await
                            };
                            if retry_res == Ok(ActionEffect::Done) {
                                let released_gen = self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
                                taint.tainted_at_gen = taint.tainted_at_gen.max(released_gen);
                            } else {
                                remaining.push(pending);
                            }
                        }
                    }
                }
                let all_confirmed = remaining.is_empty();
                {
                    let mut tainted_map = self
                        .adapter_tainted
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    match tainted_map.get_mut(device_id) {
                        Some(stored) if stored.taint_id == taint.taint_id => {
                            stored.tainted_at_gen = stored.tainted_at_gen.max(taint.tainted_at_gen);
                            stored.pending_releases = remaining;
                        }
                        Some(_) => {
                            return Err(PhoneError::TaintedSession {
                                call_id: 0,
                                reason: "a newer taint occurred while confirming contact release; retry recovery"
                                    .to_owned(),
                            });
                        }
                        None => {}
                    }
                }
                if !all_confirmed {
                    return Err(PhoneError::TaintedSession {
                        call_id: 0,
                        reason:
                            "touch contact release could not be confirmed; session remains tainted"
                                .to_owned(),
                    });
                }
            }
            if taint.snapshot_id.as_ref() == Some(observed_snapshot_id) {
                return Err(PhoneError::StaleSnapshot {
                    expected: "fresh post-taint observation snapshot".to_owned(),
                    got: observed_snapshot_id.as_str().to_owned(),
                });
            }
            let obs_gen = self
                .observed_snapshot_gens
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(device_id)
                .and_then(|list| {
                    list.iter()
                        .rev()
                        .find(|(id, _)| id == observed_snapshot_id)
                        .map(|(_, g)| *g)
                });
            if obs_gen.is_none_or(|g| g <= taint.tainted_at_gen) {
                return Err(PhoneError::StaleSnapshot {
                    expected: "fresh post-taint observation snapshot".to_owned(),
                    got: observed_snapshot_id.as_str().to_owned(),
                });
            }
            clearing_taint_id = Some(taint.taint_id);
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
        let mut tainted = self
            .adapter_tainted
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match (tainted.get(device_id), clearing_taint_id) {
            (Some(current), Some(expected_id))
                if current.taint_id == expected_id && current.pending_releases.is_empty() =>
            {
                tainted.remove(device_id);
            }
            (Some(_), _) => {
                return Err(PhoneError::TaintedSession {
                    call_id: 0,
                    reason: "a newer taint occurred during clear_taint; session remains tainted"
                        .to_owned(),
                });
            }
            (None, _) => {}
        }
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

    /// One `background: true` sidecar observation for a wait that reports no elements (`waitStable`):
    /// the same redaction and policy check as [Self::observe], but nothing reaches the snapshot cache,
    /// so a later bare `@eN` action still targets the snapshot the caller saw, never a frame sampled
    /// while waiting.
    pub(super) async fn observe_background_for_wait(
        &self,
        target: &CommandTarget,
    ) -> CommandReceipt {
        let mut receipt = match self.sidecar.observe_background_with_identity(target).await {
            Ok((r, _peer)) => r,
            Err(err) => return sidecar_error_receipt("phone.observe", &err, false),
        };
        crate::protocol::redact_secure_element_values(&mut receipt.detail);
        if receipt.verdict == CommandVerdict::Confirmed {
            let fg_bundle = parse_cached_observation(&receipt).foreground_bundle;
            let platform = self.resolve_device_platform(&target.device_id).await;
            if let PolicyDecision::Deny { code, reason } =
                self.policy_guard.evaluate(&PolicyContext {
                    device_id: target.device_id.clone(),
                    platform,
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

    /// Captures a fresh observation, optionally asking the sidecar for an inline PNG screenshot
    /// (`includeImage: true`) subject to caller-side fail-closed privacy checks.
    pub async fn observe_with_image(
        &self,
        target: impl Into<CommandTarget>,
        include_image: bool,
    ) -> CommandReceipt {
        let target = target.into();
        let device_id = target.device_id.clone();
        // Stamp observation generation BEFORE dispatching the capture so a response that arrives
        // after a concurrent taint or TouchCancel release can never pass as a post-release capture.
        let capture_started_gen = self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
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
            self.record_observed_snapshot(&device_id, guard, capture_started_gen);
            let platform = self.resolve_device_platform(&device_id).await;
            if let PolicyDecision::Deny { code, reason } =
                self.policy_guard.evaluate(&PolicyContext {
                    device_id: device_id.clone(),
                    platform,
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

    pub(crate) async fn sidecar_capabilities_with_peer(
        &self,
    ) -> (SidecarCapabilities, Option<UdsPeerIdentity>) {
        let Ok(pre_key) = self.sidecar.instance_key().await else {
            *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return (SidecarCapabilities::default(), None);
        };
        if let Some((cached_key, cached_caps)) = self
            .sidecar_caps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            && *cached_key == pre_key
        {
            return (*cached_caps, Some(cached_key.peer_identity()));
        }
        match self.sidecar.probe_capabilities_with_identity().await {
            Ok((probed, probe_peer)) => match self.sidecar.instance_key().await {
                Ok(post_key) if pre_key.matches_probe_and_post(probe_peer, &post_key) => {
                    let peer = post_key.peer_identity();
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((post_key, probed));
                    (probed, Some(peer))
                }
                _ => {
                    // Daemon identity changed or disappeared mid-probe: never attach old capabilities
                    // to a replacement daemon; fail closed until a clean probe completes.
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    (SidecarCapabilities::default(), None)
                }
            },
            Err(PhoneError::Unimplemented(_)) => {
                // Legacy daemon lacking both `status` and `ping`: fail closed to default capabilities,
                // caching only when the live daemon inode/path remained stable across the probe.
                let caps = SidecarCapabilities::default();
                if let Ok(post_key) = self.sidecar.instance_key().await {
                    #[cfg(unix)]
                    let stable = pre_key.socket_path == post_key.socket_path
                        && pre_key.socket_dev == post_key.socket_dev
                        && pre_key.socket_ino == post_key.socket_ino;
                    #[cfg(not(unix))]
                    let stable = pre_key.socket_path == post_key.socket_path;
                    if stable {
                        let peer = post_key.peer_identity();
                        *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some((post_key, caps));
                        return (caps, Some(peer));
                    }
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                } else {
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
                (caps, None)
            }
            Err(_) => {
                *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                (SidecarCapabilities::default(), None)
            }
        }
    }

    pub(super) async fn sidecar_capabilities(&self) -> SidecarCapabilities {
        self.sidecar_capabilities_with_peer().await.0
    }

    /// Merges live security fields from an internal `background: true` foreground probe into
    /// `last_observed`. The caller's active `snapshot_id` and `cover_elements` stay intact: a ref
    /// action keeps targeting the snapshot the caller saw, and the daemon checks every snapshot ID
    /// it receives (`stale_snapshot` once it no longer holds it). The host cannot tell whether a
    /// sidecar that does not advertise `backgroundObserve` honored `background: true`, and the
    /// pinned agent-iphone (v0.1.0-alpha.13) honors it without advertising it, so clearing the
    /// snapshot there refused every ref tap and fill.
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
            if probe.secure_boxes_complete {
                // The probe read the whole tree: its secure boxes are the screen's, including none
                // at all once a password screen is gone, whatever the caller observed before.
                existing.secure_boxes = probe.secure_boxes;
                existing.secure_boxes_complete = true;
            } else {
                // A probe without a readable tree cannot prove a box is gone: keep every box
                // already screened and add the ones it did see.
                for b in probe.secure_boxes {
                    if !existing.secure_boxes.contains(&b) {
                        existing.secure_boxes.push(b);
                    }
                }
                existing.secure_boxes_complete = false;
            }
            if probe.platform.is_some() {
                existing.platform = probe.platform;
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
    ///
    /// When `require_fresh_secure_boxes` is true (e.g., swipe trajectory screening), the fast path
    /// requires the sidecar to also advertise `capabilities.atomicSwipeSecureScreening`; otherwise
    /// a fresh background probe runs so newly appeared secure elements cannot be crossed.
    pub(super) async fn verify_sidecar_mutation_foreground(
        &self,
        target: &CommandTarget,
        method: &str,
        open_app_bundle: Option<&str>,
        require_fresh_secure_boxes: bool,
    ) -> Result<VerifiedSidecarForeground, CommandReceipt> {
        self.verify_sidecar_mutation_foreground_inner(
            target,
            method,
            open_app_bundle,
            require_fresh_secure_boxes,
            false,
        )
        .await
    }

    pub(super) async fn verify_sidecar_mutation_foreground_inner(
        &self,
        target: &CommandTarget,
        method: &str,
        open_app_bundle: Option<&str>,
        require_fresh_secure_boxes: bool,
        allow_unlocked_home_escape: bool,
    ) -> Result<VerifiedSidecarForeground, CommandReceipt> {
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
            let platform = self.resolve_device_platform(device_id).await;
            if let PolicyDecision::Deny { code, reason } =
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
                return Err(refused(&code, &reason));
            }
            return Ok(VerifiedSidecarForeground {
                bundle: Some(bundle.to_owned()),
                expected_peer: None,
            });
        }

        let (caps, expected_peer) = self.sidecar_capabilities_with_peer().await;
        if self.require_device_foreground_binding && !caps.foreground_binding {
            return Err(refused(
                "foreground_binding_unsupported",
                "sidecar does not advertise atomic on-device foregroundBinding capability",
            ));
        }

        // Fast path ONLY when the sidecar explicitly advertises atomic `foregroundBinding` +
        // `dispatchSecurityGuard` (and `atomicSwipeSecureScreening` when trajectory screening is
        // required) AND we hold a verified `expected_peer` to bind the dispatch socket.
        if caps.foreground_binding
            && caps.dispatch_security_guard
            && (!require_fresh_secure_boxes || caps.atomic_swipe_secure_screening)
            && expected_peer.is_some()
        {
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
                    if !allow_unlocked_home_escape {
                        return Err(refused(
                            "secure_screen_detected",
                            "secure screen detected before mutating action",
                        ));
                    }
                    // Fall through to the live background probe so unlocked Home escape never
                    // relies on stale cached lock or foreground state.
                } else if obs.locked == Some(false)
                    && let Some(fg) = obs.foreground_bundle
                {
                    let platform = self.resolve_device_platform(device_id).await;
                    if let PolicyDecision::Deny { code, reason } =
                        self.policy_guard.evaluate(&PolicyContext {
                            device_id: device_id.clone(),
                            platform,
                            foreground_bundle: Some(fg.clone()),
                            allow_control: true,
                            method: method.to_owned(),
                            is_mutating: true,
                            secret_handle: None,
                        })
                    {
                        return Err(refused(&code, &reason));
                    }
                    return Ok(VerifiedSidecarForeground {
                        bundle: Some(fg),
                        expected_peer,
                    });
                }
            }
        }

        // Live security verification via `observe_background_with_identity` (`background: true`):
        // verifies fresh lock state, secure-screen status, secure boxes, foreground bundle, and
        // captures the answering daemon's peer identity so dispatch stays bound to that exact instance.
        let prev_fg = self.last_foreground_bundle(device_id);
        let (fresh_obs, probe_peer) =
            match self.sidecar.observe_background_with_identity(target).await {
                Ok((r, peer)) if r.verdict == CommandVerdict::Confirmed => (r, peer),
                Ok((r, _)) => {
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
        // If we already verified a capability peer above and the observation answered from a
        // different daemon instance, fail closed instead of mixing capabilities across instances.
        if let Some(cap_peer) = expected_peer
            && cap_peer != probe_peer
        {
            *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return Err(refused(
                "control_locked",
                "sidecar daemon identity changed during foreground verification; retry",
            ));
        }
        let fresh_guard = parse_cached_observation(&fresh_obs);
        if let Some(platform) = fresh_guard.platform {
            self.note_device_platform(device_id, platform);
        }
        let fresh_fg = fresh_guard.foreground_bundle.clone();
        let fresh_locked = fresh_guard.locked;
        let fresh_secure = fresh_guard.secure_screen_detected;
        let fresh_boxes_complete = fresh_guard.secure_boxes_complete;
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
        let has_nonempty_fg = fresh_fg
            .as_deref()
            .is_some_and(|bundle| !bundle.trim().is_empty());
        let mut unlocked_home_escape = false;
        if fresh_secure {
            // Permit single-action Button("home") escape from an unlocked FLAG_SECURE screen
            // ONLY when the device is explicitly unlocked, the live foreground bundle is known
            // (non-empty) so PolicyGuard & atomic binding still apply, and the exact answering
            // sidecar peer explicitly enforces atomic on-device foregroundBinding.
            let can_escape = allow_unlocked_home_escape
                && fresh_locked == Some(false)
                && has_nonempty_fg
                && caps.foreground_binding
                && expected_peer == Some(probe_peer);
            if !can_escape {
                return Err(refused(
                    "secure_screen_detected",
                    "secure screen detected before mutating action",
                ));
            }
            unlocked_home_escape = true;
        }
        let platform = self.resolve_device_platform(device_id).await;
        if let PolicyDecision::Deny { code, reason } = self.policy_guard.evaluate(&PolicyContext {
            device_id: device_id.clone(),
            platform,
            foreground_bundle: fresh_fg.clone(),
            allow_control: true,
            method: method.to_owned(),
            is_mutating: true,
            secret_handle: None,
        }) {
            return Err(refused(&code, &reason));
        }
        if !unlocked_home_escape && fg_changed {
            return Err(refused(
                "foreground_changed",
                "foreground app changed since last observation; re-observe before acting",
            ));
        }
        if require_fresh_secure_boxes && !fresh_boxes_complete {
            // The probe did not account for every element, so a secure field that just appeared
            // could be on the trajectory: screening needs the whole tree.
            return Err(refused(
                "policy_denied",
                "live screen could not be fully read to screen the swipe for secure elements; observe and retry",
            ));
        }
        Ok(VerifiedSidecarForeground {
            bundle: fresh_fg,
            expected_peer: Some(probe_peer),
        })
    }
}
