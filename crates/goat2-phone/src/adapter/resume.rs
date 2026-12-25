//! Control-lease management, device resume, and emergency-stop recovery on [`Goat2PhoneAdapter`].

use super::*;

impl Goat2PhoneAdapter {
    /// Claims exclusive control on `device_id` when unheld (fails closed if another owner holds it).
    pub async fn claim_control(
        &self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let owner = owner.into();
        if self.use_sidecar_for(device_id).await {
            self.note_sidecar_device(device_id);
            if let Err(err) = self.deliver_owed_resume(device_id).await {
                tracing::warn!(error = %err, "the phone sidecar did not take an earlier resume");
                return Err(ControlLockDenied::Paused {
                    device_id: device_id.to_owned(),
                });
            }
            let res = self.sidecar.claim_control(device_id, &owner).await;
            if matches!(res, Err(ControlLockDenied::Paused { .. })) {
                self.latch_sidecar_paused(device_id);
            }
            return res;
        }
        self.engine.claim_control(device_id, owner).await
    }

    /// Grants exclusive control on `device_id` to `owner` (preempting any prior holder).
    pub async fn grant_control(
        &self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, PhoneError> {
        let owner = owner.into();
        if self.use_sidecar_for(device_id).await {
            self.deliver_owed_resume(device_id).await?;
            return self.sidecar.grant_control(device_id, &owner).await;
        }
        self.engine.grant_control(device_id, owner).await
    }

    /// Renews an active control lease for `owner` at `expected_epoch`.
    pub async fn renew_control(
        &self,
        device_id: &str,
        owner: &str,
        expected_epoch: u64,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        self.engine
            .renew_control(device_id, owner, expected_epoch)
            .await
    }

    /// Releases an active control lease on `device_id`.
    pub async fn release_control(
        &self,
        device_id: &str,
        owner: Option<&str>,
        expected_epoch: Option<u64>,
    ) -> Result<u64, ControlLockDenied> {
        if self.use_sidecar_for(device_id).await {
            return self
                .sidecar
                .release_control(device_id, owner, expected_epoch)
                .await;
        }
        self.engine
            .release_control(device_id, owner, expected_epoch)
            .await
    }

    /// Revokes control on `device_id`, returning it to read-only mode.
    pub async fn revoke_control(&self, device_id: &str) -> Result<u64, PhoneError> {
        if self.use_sidecar_for(device_id).await {
            return self.sidecar.revoke_control(device_id).await;
        }
        self.engine.revoke_control(device_id).await
    }

    /// Pauses `device_id` and bumps `control_epoch` to fence any in-flight writers.
    pub async fn pause(&self, device_id: &str) -> Result<u64, PhoneError> {
        if self.use_sidecar_for(device_id).await {
            self.note_sidecar_device(device_id);
            self.count_device_stop(device_id);
            let res = self.sidecar.pause(device_id).await;
            if res.is_ok() {
                self.latch_sidecar_paused_with_source(device_id, PauseSource::Operator);
            }
            return res;
        }
        let was_stopped = self.is_device_stopped(device_id);
        self.count_device_stop(device_id);
        let res = self.engine.pause(device_id).await;
        if res.is_ok() {
            let key = device_id.trim().to_ascii_lowercase();
            let mut sources = self
                .engine_pause_sources
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match sources.get_mut(&key) {
                Some(existing) if existing.priority() >= PauseSource::Operator.priority() => {}
                Some(existing) => *existing = PauseSource::Operator,
                None => {
                    sources.insert(key, PauseSource::Operator);
                }
            }
            drop(sources);
            if !was_stopped && self.is_device_stopped(device_id) {
                self.notify_pause_state_changed();
            }
        }
        res
    }

    /// Resumes a paused device (stays read-only until control is re-granted).
    pub async fn resume(&self, device_id: &str) -> Result<u64, PhoneError> {
        let local_present = self.engine.has_local_device(device_id).await
            || self.engine.is_device_paused(device_id);
        let use_sidecar = self.use_sidecar_for(device_id).await;
        let res = if use_sidecar {
            let sidecar_res = self.resume_in_sidecar(device_id).await;
            if local_present {
                let _ = self.engine.resume_if_present(device_id).await;
                match sidecar_res {
                    Ok(epoch) => Ok(epoch),
                    Err(PhoneError::DeviceNotFound(_)) => Ok(0),
                    Err(err) => Err(err),
                }
            } else {
                sidecar_res
            }
        } else {
            self.engine.resume(device_id).await
        };
        if res.is_ok() {
            self.clear_device_stopped_state(device_id).await;
        }
        res
    }

    pub(super) async fn clear_device_stopped_state(&self, device_id: &str) {
        let was_stopped = self.is_device_stopped(device_id);
        let was_global = self.privacy_curtain.is_global_curtain();
        self.forget_device_pause(device_id);
        let mut remaining_sidecar: Vec<String> = self
            .pauses()
            .stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();
        if self.privacy_curtain.is_global_curtain() {
            if remaining_sidecar.is_empty()
                && self.has_active_sidecar().await
                && let Ok(listed) = self.sidecar.list_devices().await
            {
                // Update known_sidecar_devices BEFORE locking the stopped devices so locks
                // are never nested in inverted order across concurrent single/global resumes.
                for dev in &listed {
                    self.note_sidecar_device(&dev.device_id);
                }
                let mut stopped = self
                    .pauses()
                    .stopped
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                for dev in listed {
                    if !dev.device_id.eq_ignore_ascii_case(device_id) {
                        stopped.insert(dev.device_id.clone());
                        remaining_sidecar.push(dev.device_id);
                    }
                }
            }
            // Demote global curtain onto any still-stopped sidecar or local devices so the
            // resumed device is immediately usable while unresumed devices stay curtained.
            for other_id in &remaining_sidecar {
                self.privacy_curtain.set_device_curtain(other_id, true);
            }
            for dev in self.engine.list_devices().await {
                if !dev.device_id.eq_ignore_ascii_case(device_id)
                    && self
                        .engine
                        .lock_state(&dev.device_id)
                        .await
                        .is_some_and(|l| l.paused)
                {
                    self.privacy_curtain
                        .set_device_curtain(&dev.device_id, true);
                }
            }
            self.privacy_curtain.set_global_curtain(false);
        }
        // Always demote CommandEngine's global emergency-stop flag onto remaining paused local
        // devices even if a shared curtain gate was already demoted earlier.
        self.engine.demote_global_emergency_stop().await;
        if was_stopped != self.is_device_stopped(device_id)
            || was_global != self.privacy_curtain.is_global_curtain()
        {
            self.notify_pause_state_changed();
        }
    }

    /// Ends a pause that no person made when the session of an emulator or simulator closes (#6793),
    /// under the rules of [Self::recover_transition_pause]. When the device is already gone, the
    /// pause waits for the next time it is opened. Never starts the sidecar. Also clears cached
    /// observations of `device_id`. False when the device stays paused.
    pub async fn clear_ephemeral_pause(
        &self,
        device_id: &str,
        is_person_active: &(dyn Fn() -> bool + Send + Sync),
    ) -> bool {
        if self
            .pause_source(device_id)
            .is_some_and(|source| !source.is_nobodys())
        {
            return false;
        }
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|id, _| !id.eq_ignore_ascii_case(device_id));
        self.observed_snapshot_gens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|id, _| !id.eq_ignore_ascii_case(device_id));
        if crate::is_companion_id(device_id) {
            return true;
        }
        if self.has_active_sidecar().await {
            // The sidecar may hold a pause this host has not seen yet: reading the lock records it.
            let _ = self.sidecar.lock_state(device_id).await.map(|lock| {
                if lock.paused {
                    self.latch_sidecar_paused(device_id);
                }
            });
        }
        self.recover_transition_pause(device_id, false, is_person_active)
            .await
    }

    /// Resumes `device_id` without triggering unsolicited sidecar spawning when no sidecar is active.
    pub async fn resume_device_best_effort(&self, device_id: &str) -> Result<bool, PhoneError> {
        if self.engine.has_local_device(device_id).await || self.engine.is_device_paused(device_id)
        {
            self.engine.resume_if_present(device_id).await?;
        }
        if !crate::is_companion_id(device_id) {
            if self.has_active_sidecar().await {
                match self.resume_in_sidecar(device_id).await {
                    Ok(_) => {}
                    // Unplugged: the sidecar still stores its pause.
                    Err(PhoneError::DeviceNotFound(_)) => self.owe_resume(device_id),
                    Err(err) => return Err(err),
                }
            } else {
                self.owe_resume(device_id);
            }
        }
        self.clear_device_stopped_state(device_id).await;
        Ok(true)
    }

    /// Resumes all paused or emergency-stopped devices across local drivers and any active sidecar.
    ///
    /// A device that is paused or stopped on its own meanwhile stays so.
    pub async fn resume_all(&self) -> Result<usize, PhoneError> {
        let stops = self.privacy_curtain.stops_of("");
        let before = self.privacy_curtain.stops_by_device();
        let stopped_since = |id: &str| {
            let id = id.trim().to_ascii_lowercase();
            self.stopped_since(&before).contains(&id)
        };
        // Keep the global privacy curtain raised until sidecar resume completes.
        let mut resumed = self.engine.resume_all_local().await;
        let mut sidecar_targets: BTreeSet<String> = self
            .known_sidecar_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();
        sidecar_targets.extend(
            self.pauses()
                .stopped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .cloned(),
        );
        sidecar_targets.extend(
            self.pauses()
                .paused
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .keys()
                .cloned(),
        );
        // Companion phones were resumed with the engine above; the sidecar does not know them.
        sidecar_targets.retain(|id| {
            let companion = crate::is_companion_id(id);
            if companion {
                self.privacy_curtain.set_device_curtain(id, false);
            }
            !companion
        });
        let mut first_err: Option<PhoneError> = None;
        let mut failed_ids: Vec<String> = Vec::new();
        let mut sidecar_global_failed = false;
        if self.has_active_sidecar().await {
            match self.sidecar.list_devices().await {
                Ok(listed) => {
                    for dev in listed {
                        self.note_sidecar_device(&dev.device_id);
                        // The sidecar's global resume forgets this.
                        if !matches!(self.sidecar.is_tainted(&dev.device_id).await, Ok(false)) {
                            self.mark_adapter_tainted(&dev.device_id);
                        }
                        sidecar_targets.insert(dev.device_id);
                    }
                }
                Err(err) => {
                    sidecar_global_failed = true;
                    first_err = Some(err);
                }
            }
            match self.sidecar.resume_all().await {
                Ok(true) => self.forget_owed_resumes(),
                Ok(false) => {}
                Err(err) => {
                    sidecar_global_failed = true;
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
            for id in &sidecar_targets {
                if stopped_since(id) {
                    continue;
                }
                match self.resume_in_sidecar(id).await {
                    Ok(_) | Err(PhoneError::DeviceNotFound(_)) => {
                        self.privacy_curtain.set_device_curtain(id, false);
                        resumed += 1;
                    }
                    Err(_) if stopped_since(id) => {}
                    Err(err) => {
                        failed_ids.push(id.clone());
                        if first_err.is_none() {
                            first_err = Some(err);
                        }
                    }
                }
            }
        } else {
            self.owe_resume_all(&before);
            for id in &sidecar_targets {
                self.privacy_curtain.set_device_curtain(id, false);
            }
            resumed += sidecar_targets.len();
        }
        // The resumes above may have ended a pause made meanwhile.
        for id in self.stopped_since(&before) {
            let local = self.engine.list_devices().await.into_iter();
            for dev in local.filter(|d| d.device_id.eq_ignore_ascii_case(&id)) {
                let _ = self.engine.pause(&dev.device_id).await;
            }
            let listed = sidecar_targets.iter().find(|t| t.eq_ignore_ascii_case(&id));
            if let Some(listed) = listed
                && self.has_active_sidecar().await
                && let Err(err) = self.sidecar.pause(listed).await
                && !matches!(err, PhoneError::DeviceNotFound(_))
            {
                failed_ids.push(listed.clone());
                first_err.get_or_insert(err);
            }
        }
        let stopped_again = {
            let _global = self
                .pauses()
                .global
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let stopped_again = self.privacy_curtain.stops_of("") != stops;
            if !stopped_again {
                self.end_pauses_since(&before, &sidecar_targets, &failed_ids);
                if !sidecar_global_failed {
                    self.privacy_curtain.set_global_curtain(false);
                }
            }
            stopped_again
        };
        if stopped_again {
            // Everything was stopped again meanwhile. That one counts.
            if self.has_active_sidecar().await {
                self.sidecar.emergency_stop_all().await?;
            }
            return Err(PhoneError::ControlLocked(
                "the devices were stopped again while they were being resumed".to_owned(),
            ));
        }
        if sidecar_global_failed {
            // Sidecar discovery or global resume failed before all sidecar devices were verified:
            // fail closed by keeping the global curtain raised and surfacing the transport error.
            return Err(first_err.unwrap_or_else(|| {
                PhoneError::Transport("sidecar resume_all failed before verifying devices".into())
            }));
        }
        self.notify_pause_state_changed();
        if let Some(err) = first_err
            && !failed_ids.is_empty()
        {
            return Err(err);
        }
        Ok(resumed)
    }

    /// Clears every pause record, except those of devices paused since `before` and of the ones that
    /// could not be resumed.
    fn end_pauses_since(
        &self,
        before: &BTreeMap<String, u64>,
        sidecar_targets: &BTreeSet<String>,
        failed_ids: &[String],
    ) {
        let again = self.stopped_since(before);
        let is_again = |id: &str| again.contains(&id.trim().to_ascii_lowercase());
        let mut stopped = self
            .pauses()
            .stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut paused = self
            .pauses()
            .paused
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut engine_sources = self
            .engine_pause_sources
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        stopped.retain(|id| is_again(id));
        paused.retain(|id, _| is_again(id));
        engine_sources.retain(|id, _| is_again(id));
        for id in &again {
            let id = sidecar_targets
                .iter()
                .find(|t| t.eq_ignore_ascii_case(id))
                .unwrap_or(id);
            self.privacy_curtain.set_device_curtain(id, true);
        }
        for id in failed_ids {
            paused.insert(id.trim().to_ascii_lowercase(), PauseSource::EmergencyStop);
            stopped.insert(id.clone());
            self.privacy_curtain.set_device_curtain(id, true);
        }
    }
}
