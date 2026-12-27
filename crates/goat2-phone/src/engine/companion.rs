//! Companion phone sessions: registered while connected, kept while away.

use super::*;

impl CommandEngine {
    /// Whether any in-process driver other than a companion phone is registered.
    pub(crate) async fn has_in_process_device(&self) -> bool {
        let state = self.state.lock().await;
        state.sessions.values().any(|s| !s.companion)
    }

    /// The companion phones connected now.
    pub(crate) async fn companion_devices(&self) -> Vec<DeviceDescriptor> {
        let state = self.state.lock().await;
        state
            .sessions
            .values()
            .filter(|s| s.companion && s.online)
            .map(|s| s.descriptor.clone())
            .collect()
    }

    /// Registers a companion phone's driver. A phone seen before keeps its taint, wait-auth handoff,
    /// pause and stop. Its control lease ends, also when this link replaces one that is still open:
    /// whoever held it has to look and claim again. While an emergency stop is
    /// active the phone starts stopped, so resuming another device never makes it usable.
    pub(crate) async fn register_companion(
        &self,
        descriptor: DeviceDescriptor,
        driver: Arc<dyn PhoneDriver>,
    ) {
        let mut state = self.state.lock().await;
        let id = descriptor.device_id.clone();
        state.locks.ensure_device(&id);
        let stopped = state.emergency_stopped || self.privacy_curtain.is_global_curtain();
        match state.sessions.get_mut(&id) {
            Some(session) => {
                session.descriptor = descriptor;
                session.driver = driver;
                session.last_observation = None;
                session.companion = true;
                session.online = true;
                let _ = state.locks.release(&id, None, None);
            }
            None => {
                state.sessions.insert(
                    id.clone(),
                    DeviceSession {
                        descriptor,
                        driver,
                        taint: TaintTracker::new(),
                        wait_auth: WaitAuthController::new(),
                        last_observation: None,
                        emergency_stopped: false,
                        release_owed: false,
                        release_turn: Arc::default(),
                        companion: true,
                        online: true,
                    },
                );
            }
        }
        if stopped {
            if let Some(session) = state.sessions.get_mut(&id) {
                session.emergency_stopped = true;
            }
            if state.locks.pause(&id).is_ok() {
                self.note_device_paused(&id, true);
            }
            self.privacy_curtain.set_device_curtain(&id, true);
        }
        state.sync_fence(&id);
    }

    /// The companion phone's connection ended. Its lease ends; everything else is kept.
    pub(crate) async fn unregister_companion(&self, device_id: &str) {
        let mut state = self.state.lock().await;
        let Some(session) = state.sessions.get_mut(device_id) else {
            return;
        };
        if !session.companion {
            return;
        }
        session.online = false;
        session.last_observation = None;
        let _ = state.locks.release(device_id, None, None);
        state.sync_fence(device_id);
    }

    /// The control epoch `owner` holds on a companion phone, when input for that owner would be
    /// admitted right now. Read under one lock, so no single check can be stale against another.
    pub(crate) async fn admit_companion_control(
        &self,
        device_id: &str,
        owner: &str,
    ) -> Result<u64, &'static str> {
        if self.privacy_curtain.is_active(device_id) {
            return Err("privacy_curtain_active");
        }
        let state = self.state.lock().await;
        let session = state
            .sessions
            .get(device_id)
            .filter(|s| s.companion && s.online)
            .ok_or("device_not_found")?;
        if state.emergency_stopped || session.emergency_stopped {
            return Err("emergency_stopped");
        }
        let lock = state.locks.get(device_id).ok_or("device_not_found")?;
        if lock.paused {
            return Err("control_paused");
        }
        if !lock.allow_control || lock.owner.as_deref() != Some(owner) {
            return Err("control_locked");
        }
        let epoch = lock.control_epoch;
        state
            .locks
            .validate_epoch_detailed(device_id, epoch)
            .map_err(|denied| denied.error_code())?;
        if session.taint.is_tainted() {
            return Err("tainted_session");
        }
        if session.wait_auth.is_pending() {
            return Err("wait_auth_pending");
        }
        Ok(epoch)
    }

    /// The driver's picture, or the code of what kept it back.
    pub(crate) async fn capture_screen_image(
        &self,
        device_id: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let driver = {
            let state = self.state.lock().await;
            state.sessions.get(device_id).map(|s| Arc::clone(&s.driver))
        };
        let Some(driver) = driver else {
            return Ok(None);
        };
        driver
            .capture_screen_image(device_id)
            .await
            .map_err(|err| match err {
                PhoneError::PolicyDenied { code, .. } | PhoneError::Busy { code, .. } => code,
                _ => "screenshot_failed".to_owned(),
            })
    }
}
