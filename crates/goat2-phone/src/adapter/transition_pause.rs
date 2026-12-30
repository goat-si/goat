//! Reopening or reconnecting a virtual device can clear an unexplained pause left by a restart or
//! disconnect (#7070). Physical devices always require a person's resume.

use super::*;

impl Goat2PhoneAdapter {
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

    /// Return true if unpaused. Require a listed virtual device and a confirmed non-secure screen.
    /// Preserve human pauses, takeovers, emergency stops, curtains, handoffs and active use.
    /// `may_start` permits starting the sidecar. All input checks still apply.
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
        // Missing secure-screen evidence blocks recovery.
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
