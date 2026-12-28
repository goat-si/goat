//! Resumes and the sidecar's stored stops.
//!
//! The sidecar keeps every pause and emergency stop on disk. After a restart it still refuses input
//! because of them, although its lock then reads as not paused, and after a global stop it cannot
//! resume one device alone. A resume that did not reach it leaves the phone refusing all input
//! while nothing on this host says that it is paused (#7070).
//!
//! Only a person's resume ends a stored global stop ([Goat2PhoneAdapter::resume_in_sidecar]). One
//! made while the sidecar is down is remembered and delivered before control is next handed out.

use super::*;

/// What is paused in one sidecar, and which resumes it was not told about. The adapters that share
/// a sidecar share this too: a person pauses an iPhone through one and an agent asks through another.
#[derive(Debug, Default)]
pub(crate) struct SharedPauses {
    /// Devices stopped by an emergency stop, under the id they are known by.
    pub(super) stopped: StdMutex<BTreeSet<String>>,
    /// Paused devices (in lowercase) with the strongest reason, so that the host's overlays never
    /// disagree with the sidecar's lock (#6793).
    pub(super) paused: StdMutex<BTreeMap<String, PauseSource>>,
    owed: StdMutex<OwedResume>,
    delivery: tokio::sync::Mutex<()>,
    /// One recovery of a virtual device at a time: opening it and the device list can both ask.
    pub(super) recovery: tokio::sync::Mutex<()>,
    /// Held while a global stop is recorded, and while the end of one is.
    pub(super) global: StdMutex<()>,
}

#[derive(Debug, Default)]
struct OwedResume {
    /// Every device was resumed, except for these (in lowercase): paused since, or already told.
    all: bool,
    except: BTreeSet<String>,
    /// Devices resumed one by one, in lowercase.
    devices: BTreeSet<String>,
}

impl OwedResume {
    fn covers(&self, device_id: &str) -> bool {
        let id = key(device_id);
        self.devices.contains(&id) || (self.all && !self.except.contains(&id))
    }

    fn settle(&mut self, device_id: &str) {
        let id = key(device_id);
        self.devices.remove(&id);
        if self.all {
            self.except.insert(id);
        }
    }
}

fn key(device_id: &str) -> String {
    device_id.trim().to_ascii_lowercase()
}

fn stopped_again() -> PhoneError {
    PhoneError::ControlLocked("the device was paused again while it was being resumed".to_owned())
}

impl Goat2PhoneAdapter {
    pub(super) fn pauses(&self) -> &SharedPauses {
        &self.privacy_curtain.pauses
    }

    fn owed(&self) -> std::sync::MutexGuard<'_, OwedResume> {
        self.pauses().owed.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Remembers a person's resume that the sidecar could not be told about.
    pub(super) fn owe_resume(&self, device_id: &str) {
        self.owed().devices.insert(key(device_id));
    }

    /// Remembers that a person resumed every device, except the ones paused since `before`.
    pub(super) fn owe_resume_all(&self, before: &BTreeMap<String, u64>) {
        let mut owed = self.owed();
        owed.all = true;
        owed.except = self.stopped_since(before);
    }

    /// The devices (in lowercase) paused or stopped on their own since `before` was read.
    pub(super) fn stopped_since(&self, before: &BTreeMap<String, u64>) -> BTreeSet<String> {
        let mut now = self.privacy_curtain.stops_by_device();
        now.retain(|id, stops| before.get(id) != Some(&*stops));
        now.into_keys().collect()
    }

    /// Counts a pause or stop of this device, so that a resume under way notices it, and forgets an
    /// older resume of it. In this order: whoever reads the new count finds the resume gone.
    pub(super) fn count_device_stop(&self, device_id: &str) {
        self.owed().settle(device_id);
        self.privacy_curtain.count_stop(Some(device_id));
    }

    pub(crate) fn count_global_stop(&self) {
        self.forget_owed_resumes();
        self.privacy_curtain.count_stop(None);
    }

    pub(super) fn forget_owed_resumes(&self) {
        *self.owed() = OwedResume::default();
    }

    /// Resumes a device in the running sidecar for a person. After a global stop every other device
    /// is paused again, unless a person resumed it too. Fails when the device is stopped again
    /// meanwhile, and then leaves it stopped in the sidecar.
    pub(super) async fn resume_in_sidecar(&self, device_id: &str) -> Result<u64, PhoneError> {
        let stops = self.privacy_curtain.stops_of(device_id);
        self.resume_in_sidecar_since(device_id, stops).await
    }

    async fn resume_in_sidecar_since(
        &self,
        device_id: &str,
        stops: (u64, u64),
    ) -> Result<u64, PhoneError> {
        let epoch = match self.sidecar.resume_unless_stopped(device_id).await {
            Err(err) if crate::sidecar::refused_by_stored_stop(&err) => {
                self.lift_stored_stop(device_id).await?;
                self.sidecar.resume_unless_stopped(device_id).await?
            }
            other => other?,
        };
        self.stop_again_if_stopped_since(device_id, stops).await?;
        self.owed().settle(device_id);
        Ok(epoch)
    }

    async fn stop_again_if_stopped_since(
        &self,
        device_id: &str,
        stops: (u64, u64),
    ) -> Result<(), PhoneError> {
        let (all, one) = self.privacy_curtain.stops_of(device_id);
        if all != stops.0 {
            self.sidecar.emergency_stop_all().await?;
        } else if one != stops.1 {
            self.sidecar.pause(device_id).await?;
        } else {
            return Ok(());
        }
        Err(stopped_again())
    }

    /// Ends the sidecar's global stop and pauses again every listed device that a person did not
    /// resume: all but `target` and the ones with a remembered resume. When that fails, everything
    /// is stopped again.
    ///
    /// The sidecar's global resume also forgets which devices are tainted, so that is kept here.
    async fn lift_stored_stop(&self, target: &str) -> Result<(), PhoneError> {
        let mut kept = Vec::new();
        let mut freed = Vec::new();
        for device in self.sidecar.list_devices().await? {
            let id = device.device_id;
            if self.sidecar.is_tainted(&id).await? {
                self.mark_adapter_tainted(&id);
            }
            if id.eq_ignore_ascii_case(target) {
                continue;
            }
            // Paused in the sidecar's own lock means paused since it started, so after a resume it
            // was not told about.
            let resumed = self.owed().covers(&id)
                && !self.is_device_stopped(&id)
                && !self.sidecar.lock_state(&id).await?.paused;
            if resumed {
                freed.push((self.privacy_curtain.stops_of(&id), id));
            } else {
                kept.push(id);
            }
        }
        self.sidecar.resume_everything().await?;
        for id in &kept {
            match self.sidecar.pause(id).await {
                Ok(_) | Err(PhoneError::DeviceNotFound(_)) => {}
                Err(err) => {
                    self.sidecar.emergency_stop_all().await?;
                    return Err(err);
                }
            }
            if !self.is_device_stopped(id) {
                // Connected after the stop: say here too that it is stopped.
                self.latch_sidecar_paused_with_source(id, PauseSource::EmergencyStop);
            }
        }
        for (stops, id) in &freed {
            // Paused while everything was being resumed: that one counts.
            if self.privacy_curtain.stops_of(id) != *stops
                && let Err(err) = self.sidecar.pause(id).await
            {
                self.sidecar.emergency_stop_all().await?;
                return Err(err);
            }
        }
        let mut owed = self.owed();
        owed.all = false;
        owed.except.clear();
        owed.devices.retain(|id| kept.iter().any(|k| key(k) == *id));
        Ok(())
    }

    /// Tells the sidecar about a resume it missed, before control of `device_id` is handed out. It
    /// never resumes a device that this host or the running sidecar holds as paused.
    pub(super) async fn deliver_owed_resume(&self, device_id: &str) -> Result<(), PhoneError> {
        // One at a time: a second delivery would end the control the first one led to.
        let _delivering = self.pauses().delivery.lock().await;
        // Read first: a stop from here on is noticed after the resume.
        let stops = self.privacy_curtain.stops_of(device_id);
        if !self.owed().covers(device_id) || self.is_device_stopped(device_id) {
            return Ok(());
        }
        // The sidecar knows a device only by its exact id.
        let exact = |devices: Vec<DeviceDescriptor>| {
            let mut ids = devices.into_iter().map(|d| d.device_id);
            ids.find(|id| id.eq_ignore_ascii_case(device_id))
        };
        let mut id = exact(self.sidecar.list_devices().await?);
        if id.is_none() {
            id = exact(self.sidecar.refresh_devices().await?);
        }
        let Some(id) = id else {
            // Not connected: the resume waits for it.
            return Ok(());
        };
        let lock = self.sidecar.lock_state(&id).await?;
        if lock.paused {
            self.latch_sidecar_paused(&id);
            return Err(stopped_again());
        }
        if lock.owner.is_some() {
            // Somebody controls it already. The claim answers that.
            return Ok(());
        }
        self.resume_in_sidecar_since(&id, stops).await.map(|_| ())
    }

    /// Ends the pause of one device, but no global stop that nobody resumed.
    pub(super) async fn end_pause_in_sidecar(
        &self,
        id: &str,
        stops: (u64, u64),
    ) -> Result<(), PhoneError> {
        let _delivering = self.pauses().delivery.lock().await;
        if self.owed().covers(id) {
            return self.resume_in_sidecar_since(id, stops).await.map(|_| ());
        }
        self.sidecar.resume_unless_stopped(id).await?;
        self.stop_again_if_stopped_since(id, stops).await
    }

    /// A person resumes one device through an adapter that shares its sidecar. Leaves the global
    /// curtain to the adapter that owns it. The caller knows whether the daemon runs: an adapter on a
    /// fixed socket does not.
    pub async fn resume_shared_device(
        &self,
        device_id: &str,
        daemon_runs: bool,
    ) -> Result<(), PhoneError> {
        if daemon_runs {
            match self.resume_in_sidecar(device_id).await {
                Ok(_) => {}
                Err(PhoneError::DeviceNotFound(_)) => self.owe_resume(device_id),
                Err(err) => return Err(err),
            }
        } else {
            self.owe_resume(device_id);
        }
        self.forget_device_pause(device_id);
        Ok(())
    }

    /// Clears what this host holds of one device's pause, and its curtain.
    pub(crate) fn forget_device_pause(&self, device_id: &str) {
        self.pauses()
            .stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|id| !id.eq_ignore_ascii_case(device_id));
        self.pauses()
            .paused
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key(device_id));
        self.engine_pause_sources
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key(device_id));
        self.privacy_curtain.set_device_curtain(device_id, false);
    }

    /// Follows a resume seen in the device list. It may be older than the latest stop, so it never
    /// ends an emergency stop and is never remembered.
    pub async fn follow_device_resume(&self, device_id: &str) {
        if self.is_emergency_stopped() {
            return;
        }
        if !crate::is_companion_id(device_id)
            && self.has_active_sidecar().await
            && self
                .sidecar
                .resume_unless_stopped(device_id)
                .await
                .is_err_and(|err| !matches!(err, PhoneError::DeviceNotFound(_)))
        {
            return;
        }
        let _ = self.engine.resume_if_present(device_id).await;
        self.clear_device_stopped_state(device_id).await;
    }

    /// Marks the device paused when the sidecar refused input because of a pause. The input stays
    /// refused either way.
    ///
    /// The sidecar also refuses input as paused while it cannot read its stored state, which is over
    /// by itself. So a refusal that names no person or stop, and that the sidecar's own lock does not
    /// confirm, has to happen twice in a row. Then it is shown as a pause that a person can end.
    ///
    /// Every answer to an input passes here, so a lock it names is remembered too.
    pub(super) async fn note_sidecar_pause_refusal(
        &self,
        device_id: &str,
        receipt: &CommandReceipt,
    ) {
        self.note_receipt_lock(device_id, receipt);
        let unconfirmed = || {
            self.unconfirmed_pauses
                .lock()
                .unwrap_or_else(|e| e.into_inner())
        };
        if receipt.verdict != CommandVerdict::Refused
            || !matches!(
                receipt.error_code.as_deref(),
                Some("control_paused" | "device_paused" | "emergency_stopped")
            )
        {
            if receipt.effect != ActionEffect::NotSent {
                unconfirmed().remove(&key(device_id));
            }
            return;
        }
        let reason = receipt
            .detail
            .get("reason")
            .or_else(|| receipt.detail.get("error"))
            .and_then(Value::as_str);
        let named = PauseSource::from_reason(receipt.error_code.as_deref(), reason);
        let source = match named {
            PauseSource::Unknown => self.unexplained_source(device_id),
            named => named,
        };
        if named == PauseSource::Unknown
            && !self.is_device_stopped(device_id)
            && let Ok(lock) = self.sidecar.lock_state(device_id).await
            && !lock.paused
            && unconfirmed().insert(key(device_id))
        {
            tracing::warn!("the phone sidecar refused input as paused, but its lock is not paused");
            return;
        }
        unconfirmed().remove(&key(device_id));
        self.latch_sidecar_paused_with_source(device_id, source);
    }

    /// Emergency-stops every device: a person or an agent asked for it.
    pub async fn emergency_stop_all(&self) -> EmergencyStopReport {
        self.support_off().take();
        self.stop_everything().await
    }

    /// Atomically emergency-stops every registered device: bumps epochs, activates the
    /// global Privacy Curtain, releases HID, and stops active streams concurrently.
    pub(super) async fn stop_everything(&self) -> EmergencyStopReport {
        let was_global = self.privacy_curtain.is_global_curtain();
        {
            let _global = self
                .pauses()
                .global
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let known: Vec<String> = self
                .known_sidecar_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .cloned()
                .collect();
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
            for id in known {
                self.privacy_curtain.set_device_curtain(&id, true);
                paused.insert(id.trim().to_ascii_lowercase(), PauseSource::EmergencyStop);
                stopped.insert(id);
            }
            drop((stopped, paused));
            self.privacy_curtain.set_global_curtain(true);
            self.count_global_stop();
        }
        if !was_global {
            self.notify_pause_state_changed();
        }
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

    fn support_off(&self) -> std::sync::MutexGuard<'_, Option<Vec<(String, PauseSource)>>> {
        self.support_off_stop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Stops every device because device support was turned off. Remembers what was paused before.
    pub async fn stop_for_device_support_off(&self) -> EmergencyStopReport {
        if !self.is_emergency_stopped() {
            let held = self.held_pauses();
            *self.support_off() = Some(held);
        }
        self.stop_everything().await
    }

    /// Device support is on again: ends only the stop from turning it off. Devices that were paused
    /// before stay paused, and an emergency stop stays.
    pub async fn resume_after_device_support_on(&self) -> Result<usize, PhoneError> {
        let Some(held) = self.support_off().take() else {
            return Ok(0);
        };
        let resumed = self.resume_all().await;
        for (id, source) in held {
            if source == PauseSource::EmergencyStop {
                self.emergency_stop_device(&id).await;
                continue;
            }
            self.latch_sidecar_paused_with_source(&id, source);
            if self.engine.has_local_device(&id).await || self.has_active_sidecar().await {
                let _ = self.pause(&id).await;
            }
        }
        resumed
    }

    /// Every device a person paused or stopped on its own, under the id it is known by.
    fn held_pauses(&self) -> Vec<(String, PauseSource)> {
        let lock = |m: &StdMutex<BTreeMap<String, PauseSource>>| {
            m.lock().unwrap_or_else(|e| e.into_inner()).clone()
        };
        let mut held = lock(&self.engine_pause_sources);
        for (id, source) in lock(&self.pauses().paused) {
            if held
                .get(&id)
                .is_none_or(|known| known.priority() < source.priority())
            {
                held.insert(id, source);
            }
        }
        let known = self
            .known_sidecar_devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        held.into_iter()
            .filter(|(_, source)| *source != PauseSource::SidecarTransition)
            .map(|(id, source)| {
                let exact = known.iter().find(|k| k.eq_ignore_ascii_case(&id));
                (exact.cloned().unwrap_or(id), source)
            })
            .collect()
    }
}
