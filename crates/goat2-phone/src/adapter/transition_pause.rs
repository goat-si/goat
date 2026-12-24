//! Ending a pause that no person made, on an emulator or simulator.
//!
//! The sidecar says "paused" without saying why. After a frozen or restarted emulator, a lost
//! connection or a sidecar restart, that pause has nobody who would end it (#7070). An emulator or
//! simulator is therefore resumed when it is opened or comes back, unless this host knows of a
//! person's pause. A physical phone never is: there the same pause stays until a person resumes it.

use super::*;

impl Goat2PhoneAdapter {
    /// What a pause is called when the sidecar gives no reason for it.
    pub(super) fn unexplained_source(&self, device_id: &str) -> PauseSource {
        let is_virtual = match self.cached_device_platform(device_id) {
            Some(platform) => is_virtual(platform),
            None => device_id.trim().starts_with("emulator-"),
        };
        if is_virtual {
            PauseSource::SidecarTransition
        } else {
            PauseSource::Unknown
        }
    }

    /// Ends the pause of an emulator or simulator that works, when no person made it. True when the
    /// device is not paused any more.
    ///
    /// These stay: a person's pause or takeover, an emergency stop, a raised curtain, a step handed
    /// to a person, a person using the device, a secure screen, and every pause of a physical phone.
    /// The sidecar has to list the device as virtual and to read its screen. `may_start` allows
    /// starting it for that. Every other check of an input stays as it is.
    pub async fn recover_transition_pause(
        &self,
        device_id: &str,
        may_start: bool,
        is_person_active: &(dyn Fn() -> bool + Send + Sync),
    ) -> bool {
        let _recovering = self.pauses().recovery.lock().await;
        let held = || {
            is_person_active()
                || self.privacy_curtain.is_active(device_id)
                || self.sidecar_wait_auth_challenge(device_id).is_some()
        };
        match self.pause_source(device_id) {
            // Ended meanwhile, by a person or by the recovery before this one.
            None => return true,
            Some(source) if !source.is_nobodys() => return false,
            Some(_) => {}
        }
        if held() || !(may_start || self.has_active_sidecar().await) {
            return false;
        }
        let stops = self.privacy_curtain.stops_of(device_id);
        let Ok(devices) = self.sidecar.refresh_devices().await else {
            return false;
        };
        let listed = devices
            .into_iter()
            .find(|d| d.device_id.eq_ignore_ascii_case(device_id) && is_virtual(d.platform));
        let Some(device) = listed else {
            return false;
        };
        let id = device.device_id;
        let target = CommandTarget::new(id.clone());
        let Ok((seen, _)) = self.sidecar.observe_background_with_identity(&target).await else {
            return false;
        };
        // A frame that does not say so may show one.
        let secure = seen.detail.get("secureScreenDetected") != Some(&Value::Bool(false));
        if seen.verdict != CommandVerdict::Confirmed || secure || held() {
            return false;
        }
        match self.pause_source(device_id) {
            None => return true,
            Some(source) if !source.is_nobodys() => return false,
            Some(_) => {}
        }
        if let Err(err) = self.end_pause_in_sidecar(&id, stops).await {
            tracing::warn!(error = %err, "a virtual device stays paused");
            return false;
        }
        if self
            .pause_source(device_id)
            .is_some_and(|source| !source.is_nobodys())
        {
            // Paused by a person meanwhile: that one counts.
            let _ = self.sidecar.pause(&id).await;
            return false;
        }
        self.forget_device_pause(device_id);
        self.notify_pause_state_changed();
        true
    }
}

fn is_virtual(platform: Platform) -> bool {
    matches!(platform, Platform::AndroidEmulator | Platform::IosSimulator)
}
