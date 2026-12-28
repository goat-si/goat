//! Device state, observations and safety checks.

use super::*;
use crate::guards::detail_has_attested_surface_metadata as detail_attested;

impl Goat2PhoneAdapter {
    /// Returns `true` when global emergency stop / global privacy curtain is active.
    pub fn is_emergency_stopped(&self) -> bool {
        self.privacy_curtain.is_global_curtain()
    }

    /// Returns `true` when `device_id` is currently curtained, stopped by an emergency stop, or
    /// paused in either the sidecar or local command engine.
    pub fn is_device_stopped(&self, device_id: &str) -> bool {
        if self.privacy_curtain.is_global_curtain() || self.privacy_curtain.is_active(device_id) {
            return true;
        }
        if self.engine.is_device_paused(device_id) {
            return true;
        }
        if self
            .pauses()
            .stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|id| id.eq_ignore_ascii_case(device_id))
        {
            return true;
        }
        let key = device_id.trim().to_ascii_lowercase();
        self.pauses()
            .paused
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&key)
    }

    /// Returns the current [`ControlLockState`] for `device_id`.
    pub async fn lock_state(&self, device_id: &str) -> Option<ControlLockState> {
        if self.use_sidecar_for(device_id).await {
            let state = self.sidecar.lock_state(device_id).await.ok()?;
            if state.paused {
                self.latch_sidecar_paused(device_id);
            }
            return Some(state);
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
        // A frame that cannot tell says nothing against a lock seen before it.
        if guard.locked.is_none() && self.remembers_lock(device_id) {
            guard.locked = Some(true);
        }
        let now = std::time::Instant::now();
        guard.generation = capture_started_gen;
        guard.observed_at = Some(now);
        guard.mutated_since_observe = false;
        guard.foreground_verified_at = Some(now);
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

    #[cfg(all(test, unix))]
    pub(crate) fn last_surface_screened_for_test(&self, device_id: &str) -> bool {
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .is_some_and(|g| g.surface_screened)
    }

    pub(super) fn mark_mutated_since_observe(&self, device_id: &str) {
        if let Some(entry) = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(device_id)
        {
            entry.mutated_since_observe = true;
            entry.foreground_verified_at = None;
        }
    }

    /// Replaces the last known foreground app without touching the active snapshot.
    pub(super) fn note_live_foreground(&self, device_id: &str, bundle: &str) {
        let mut cache = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .entry(device_id.to_owned())
            .or_insert_with(CachedObservationGuard::unobserved)
            .foreground_bundle = Some(bundle.to_owned());
    }

    pub(super) fn note_foreground_verified(&self, device_id: &str) {
        if let Some(entry) = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(device_id)
        {
            entry.foreground_verified_at = Some(std::time::Instant::now());
        }
    }

    #[cfg(all(test, unix))]
    pub(crate) fn age_cached_observation_for_test(
        &self,
        device_id: &str,
        age: std::time::Duration,
    ) {
        if let Some(entry) = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(device_id)
        {
            entry.observed_at = entry.observed_at.and_then(|at| at.checked_sub(age));
            entry.foreground_verified_at = entry
                .foreground_verified_at
                .and_then(|at| at.checked_sub(age));
        }
    }

    pub(crate) fn is_adapter_tainted(&self, device_id: &str) -> bool {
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

    /// [Self::cached_snapshot_id] unless only GOAT saw that observation. A ref that names no
    /// snapshot means the last screen the agent was shown, so it must not resolve against a newer one.
    pub fn shown_snapshot_id(&self, device_id: &str) -> Option<SnapshotId> {
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .filter(|o| !o.unshown)
            .and_then(|o| o.snapshot_id.clone())
    }

    /// [Self::observe] for the host's own next step. The agent never sees this observation.
    pub async fn observe_unshown(&self, target: impl Into<CommandTarget>) -> CommandReceipt {
        let target = target.into();
        let device_id = target.device_id.clone();
        let receipt = self.observe(target).await;
        if let Some(seen) = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&device_id)
            && receipt.snapshot_id.is_some()
            && seen.snapshot_id == receipt.snapshot_id
        {
            seen.unshown = true;
        }
        receipt
    }

    /// Finds a safe text-area focus point inside `ref_id` that prefers avoiding interactive child
    /// controls (such as inline attachment chips inside a composer, #6590) while always enforcing
    /// real security/state guards (taint, privacy curtain, snapshot match, locked/secure screen,
    /// complete tree, and never tapping a secure/password element). Non-secure overlays never
    /// block focusing the editable field.
    pub fn safe_fill_focus_point(
        &self,
        device_id: &str,
        ref_id: &str,
        expected: Option<&SnapshotId>,
        _refusal_detail: &Value,
    ) -> Option<(f64, f64)> {
        if self.is_adapter_tainted(device_id) || self.privacy_curtain.is_active(device_id) {
            return None;
        }
        let cache = self.last_observed.lock().unwrap_or_else(|e| e.into_inner());
        let observed = cache.get(device_id)?;
        if expected.is_none() || observed.snapshot_id.as_ref() != expected {
            return None;
        }
        if observed.locked == Some(true) || observed.secure_screen_detected {
            return None;
        }
        let elements = observed.cover_elements.clone()?;
        drop(cache);
        crate::cover::find_safe_fill_focus_point(&elements, ref_id)
    }

    /// Rechecks a ref tap the sidecar refused with an AX cover/occlusion error (`target_covered`,
    /// `occluded_by_higher_window`, `target_obscured_by_ime`) on the cached observation, which
    /// must be the snapshot `expected` the tap was resolved against.
    ///
    /// Non-secure overlapping UI elements never block taps; only real security/state guards
    /// (taint, privacy curtain, snapshot mismatch, locked/secure screen, incomplete tree, or a
    /// secure/disabled target or secure element covering the center) keep the refusal.
    pub fn recheck_covered_ref_tap(
        &self,
        device_id: &str,
        ref_id: &str,
        expected: Option<&SnapshotId>,
        _refusal_detail: &Value,
    ) -> CoverRecheck {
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
                match self
                    .sidecar
                    .clear_taint(device_id, observed_snapshot_id)
                    .await
                {
                    Ok(_) => self.driver_taint_cleared(device_id),
                    Err(err) => {
                        if clearing_taint_id.is_none()
                            || !self.host_taint_may_end(device_id, &err).await
                        {
                            return Err(err);
                        }
                    }
                }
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
        let was_stopped = self.is_device_stopped(device_id);
        self.count_device_stop(device_id);
        self.privacy_curtain.set_device_curtain(device_id, true);
        if !self.use_sidecar_for(device_id).await {
            let report = self.engine.emergency_stop_device_report(device_id).await;
            self.engine_pause_sources
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    device_id.trim().to_ascii_lowercase(),
                    PauseSource::EmergencyStop,
                );
            if !was_stopped {
                self.notify_pause_state_changed();
            }
            return report;
        }
        self.note_sidecar_device(device_id);
        self.pauses()
            .stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(device_id.to_owned());
        self.pauses()
            .paused
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                device_id.trim().to_ascii_lowercase(),
                PauseSource::EmergencyStop,
            );
        if !was_stopped {
            self.notify_pause_state_changed();
        }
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
        if !device_id.is_some_and(crate::is_companion_id) && self.has_active_sidecar().await {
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
            Err(err) => {
                self.note_error_lock(&target.device_id, &err);
                return sidecar_error_receipt("phone.observe", &err, false);
            }
        };
        crate::refusal::normalize_policy_denied_receipt(&mut receipt);
        crate::protocol::redact_secure_element_values(&mut receipt.detail);
        if receipt
            .detail
            .get("control")
            .and_then(|c| c.get("paused"))
            .and_then(Value::as_bool)
            == Some(true)
        {
            self.latch_sidecar_paused(&target.device_id);
        }
        self.note_receipt_lock(&target.device_id, &receipt);
        if receipt.verdict != CommandVerdict::Confirmed {
            self.distrust_last_observation(&target.device_id);
        } else {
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
            if let Some(leak) = crate::guards::detect_sensitive_surface_leak(
                &self.sensitive_denylist,
                &receipt.detail,
            ) {
                let retryable_unattested = leak.code == "surface_metadata_invalid"
                    && crate::guards::detect_sensitive_surface_leak_excluding_unattested(
                        &self.sensitive_denylist,
                        &receipt.detail,
                    )
                    .is_none()
                    && crate::wait::is_retryable_transition_curtain(&receipt.detail);
                if !retryable_unattested {
                    self.distrust_last_observation(&target.device_id);
                    // The wait takes the next frame itself, so it also sees this one.
                    let mut detail = surface_reread::curtained_leak_detail(&leak, &receipt.detail);
                    if self.is_rereadable_frame(&target.device_id, &receipt).await {
                        detail[crate::wait::REREADABLE_KEY] = json!(true);
                    }
                    return CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some(leak.code.to_owned()),
                        nothing_sent: true,
                        detail,
                    };
                }
            }
        }
        receipt
    }

    pub(crate) async fn should_retry_sidecar_observe(
        &self,
        device_id: &str,
        receipt: &CommandReceipt,
    ) -> bool {
        if self.privacy_curtain.is_active(device_id) {
            return false;
        }
        match receipt.verdict {
            CommandVerdict::Refused if receipt.effect == ActionEffect::NotSent => receipt
                .error_code
                .as_deref()
                .is_some_and(crate::refusal::is_transient_transition_observe_code),
            CommandVerdict::Confirmed => {
                let fg_bundle = parse_cached_observation(receipt).foreground_bundle;
                let platform = self.resolve_device_platform(device_id).await;
                if matches!(
                    self.policy_guard.evaluate(&PolicyContext {
                        device_id: device_id.to_owned(),
                        platform,
                        foreground_bundle: fg_bundle,
                        allow_control: false,
                        method: "phone.observe".to_owned(),
                        is_mutating: false,
                        secret_handle: None,
                    }),
                    PolicyDecision::Deny { .. }
                ) {
                    return false;
                }
                if crate::guards::detect_sensitive_surface_leak_excluding_unattested(
                    &self.sensitive_denylist,
                    &receipt.detail,
                )
                .is_some()
                {
                    return false;
                }
                crate::wait::is_retryable_transition_curtain(&receipt.detail)
            }
            _ => false,
        }
    }

    pub(crate) async fn observe_sidecar_with_transition_retries<F, Fut>(
        &self,
        device_id: &str,
        max_retries: usize,
        retry_delay: std::time::Duration,
        mut observe_once: F,
    ) -> (CommandReceipt, u64)
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = CommandReceipt>,
    {
        let curtain_refusal = || CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: ActionEffect::NotSent,
            snapshot_id: None,
            error_code: Some("privacy_curtain_active".to_owned()),
            nothing_sent: true,
            detail: json!({
                "method": "phone.observe",
                "reason": "privacy curtain active or changed during observe",
                "privacyCurtainActive": true,
                "elements": [],
            }),
        };
        let has_explicit_curtain = || {
            self.privacy_curtain.is_global_curtain()
                || self.privacy_curtain.active_hold_count(device_id) > 0
        };

        let initial_curtain = self.privacy_curtain.snapshot(device_id);
        let mut capture_started_gen = self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
        if has_explicit_curtain() {
            return (curtain_refusal(), capture_started_gen);
        }

        let mut attempt = 0usize;
        let mut transport_retries = 0usize;
        let mut rereads = surface_reread::SurfaceRereads::new();
        loop {
            if attempt > 0 {
                let pre_retry = self.privacy_curtain.snapshot(device_id);
                if has_explicit_curtain() || pre_retry.active || pre_retry != initial_curtain {
                    return (curtain_refusal(), capture_started_gen);
                }
                capture_started_gen = self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
            }
            let mut current = observe_once().await;
            crate::refusal::normalize_policy_denied_receipt(&mut current);
            let curtain_after = self.privacy_curtain.snapshot(device_id);
            if has_explicit_curtain()
                || (!initial_curtain.active
                    && (curtain_after.active || curtain_after != initial_curtain))
            {
                return (curtain_refusal(), capture_started_gen);
            }
            if initial_curtain.active || attempt >= max_retries {
                return (current, capture_started_gen);
            }
            // Strictly read-only observe transport recovery (#6587): allow 1 bounded retry when a
            // system picker / remote-view transition drops the sidecar transport before returning.
            let retry_transport = current.verdict == CommandVerdict::Refused
                && current.effect == ActionEffect::NotSent
                && current.error_code.as_deref() == Some("transport_error")
                && transport_retries < 1;
            if retry_transport {
                transport_retries += 1;
            } else if !self.should_retry_sidecar_observe(device_id, &current).await
                && !self.takes_reread(device_id, &current, &mut rereads).await
            {
                rereads.mark_mismatch(&mut current);
                return (current, capture_started_gen);
            }
            attempt += 1;
            tokio::time::sleep(retry_delay).await;
        }
    }

    /// One interactive observation with every host check. An `unchanged` answer is returned as it
    /// came, unchecked, for [Self::observe_with_options] to judge.
    pub(super) async fn observe_frame(
        &self,
        target: CommandTarget,
        options: &crate::sidecar::ObserveOptions,
    ) -> CommandReceipt {
        const OBSERVE_TRANSITION_MAX_RETRIES: usize = 6;
        const OBSERVE_TRANSITION_RETRY_DELAY: std::time::Duration =
            std::time::Duration::from_millis(250);

        let device_id = target.device_id.clone();
        // Stamp observation generation BEFORE dispatching the capture so a response that arrives
        // after a concurrent taint or TouchCancel release can never pass as a post-release capture.
        let use_sidecar = self.use_sidecar_for(&device_id).await;
        let (mut receipt, capture_started_gen) = if use_sidecar {
            self.note_sidecar_device(&device_id);
            self.observe_sidecar_with_transition_retries(
                &device_id,
                OBSERVE_TRANSITION_MAX_RETRIES,
                OBSERVE_TRANSITION_RETRY_DELAY,
                || async {
                    match self.sidecar.observe_with_options(&target, options).await {
                        Ok(r) => r,
                        Err(err) => sidecar_error_receipt("phone.observe", &err, false),
                    }
                },
            )
            .await
        } else {
            let gen_before = self.obs_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let r = self.engine.execute_one(target, PhoneCommand::Observe).await;
            (r, gen_before)
        };
        crate::protocol::redact_secure_element_values(&mut receipt.detail);
        if use_sidecar
            && receipt
                .detail
                .get("control")
                .and_then(|c| c.get("paused"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            self.latch_sidecar_paused(&device_id);
        }
        if options.if_changed_since.is_some() && observe_options::claims_unchanged(&receipt) {
            return receipt;
        }
        self.note_receipt_lock(&device_id, &receipt);
        if receipt.verdict != CommandVerdict::Confirmed {
            self.distrust_last_observation(&device_id);
        } else {
            if let Some(leak) = crate::guards::detect_sensitive_surface_leak(
                &self.sensitive_denylist,
                &receipt.detail,
            ) {
                self.distrust_last_observation(&device_id);
                return CommandReceipt {
                    verdict: CommandVerdict::Refused,
                    effect: ActionEffect::NotSent,
                    snapshot_id: None,
                    error_code: Some(leak.code.to_owned()),
                    nothing_sent: true,
                    detail: surface_reread::curtained_leak_detail(&leak, &receipt.detail),
                };
            }
            if use_sidecar && detail_attested(&receipt.detail) {
                self.note_surface_attested(&device_id);
            }
            let mut guard = parse_cached_observation(&receipt);
            guard.surface_screened = detail_attested(&receipt.detail);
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
            if options.include_image && !use_sidecar {
                self.attach_in_process_image(&device_id, &mut receipt.detail)
                    .await;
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

    /// [Self::act] for one step of a host-run batch (`phone.batch` in a screen cell): the step gets
    /// batch rules, so a Home step never takes the single-action hung-app escape (#6367).
    pub async fn act_batch_step(
        &self,
        target: impl Into<CommandTarget>,
        command: PhoneCommand,
    ) -> CommandReceipt {
        self.act_with_options(target.into(), command, None, true)
            .await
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
}
