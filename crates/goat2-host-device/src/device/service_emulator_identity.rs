//! `DeviceService` emulator identity: an `emulator-<port>` serial names a console port, and another AVD can take that
//! port over. A session therefore remembers its AVD name, and ends when the serial reports another one.
use super::*;

/// `(thread_id, host_id, serial)` of an emulator session.
pub(super) type EmulatorSessionKey = (String, String, String);

/// Reason of the refusal to shut down an emulator that took over another one's port.
pub(super) const EMULATOR_REPLACED: &str = "emulator_replaced";

/// Who answers on an emulator serial right now.
enum EmulatorIdentity {
    Same,
    Replaced,
    /// adb no longer lists the serial.
    Gone,
    Unconfirmed,
}

/// Listings write an AVD's name with underscores or with spaces.
fn same_avd(a: &str, b: &str) -> bool {
    a.replace('_', " ") == b.replace('_', " ")
}

/// The AVD name of a running emulator row; a row whose name could not be read carries its serial instead.
fn running_avd<'a>(devices: &'a [DeviceSummary], host_id: &str, serial: &str) -> Option<&'a str> {
    devices
        .iter()
        .find(|d| d.host_id == host_id && d.id == serial && d.booted && !d.physical)
        .map(|d| d.name.as_str())
        .filter(|name| !name.is_empty() && *name != serial)
}

/// Remembers the AVD of each emulator session in `next` and, on a new device listing, removes the sessions whose
/// serial now belongs to another AVD. Returns the removed ones. A missing name changes nothing.
pub(super) fn end_replaced_emulator_sessions(
    remembered: &mut HashMap<EmulatorSessionKey, String>,
    next: &mut DeviceServiceState,
    devices_updated: bool,
) -> Vec<DeviceSession> {
    let key = |s: &DeviceSession| (s.thread_id.clone(), s.host_id.clone(), s.device_id.clone());
    let mut replaced = Vec::new();
    let devices = &next.devices;
    next.sessions.retain(|s| {
        if s.platform != DevicePlatform::Android
            || !operations::is_android_emulator_serial(&s.device_id)
        {
            return true;
        }
        let Some(now) = running_avd(devices, &s.host_id, &s.device_id) else {
            return true;
        };
        let known = remembered.entry(key(s)).or_insert_with(|| now.to_owned());
        if !devices_updated || same_avd(known, now) {
            return true;
        }
        replaced.push(s.clone());
        false
    });
    let open: std::collections::HashSet<_> = next.sessions.iter().map(key).collect();
    remembered.retain(|k, _| open.contains(k));
    replaced
}

/// Drops GOAT's boot record of a serial that now belongs to another AVD: GOAT did not boot that one.
pub(super) fn forget_replaced_emulator_boots(next: &mut DeviceServiceState) {
    let devices = &next.devices;
    if let Some(records) = next.booted_by.as_mut() {
        records.retain(|r| {
            !operations::is_android_emulator_serial(&r.device_id)
                || r.device_name.is_empty()
                || r.device_name == r.device_id
                || running_avd(devices, &r.host_id, &r.device_id)
                    .is_none_or(|now| same_avd(&r.device_name, now))
        });
    }
}

impl DeviceService {
    /// Ends the control and the agent files of sessions a listing removed because their port changed hands.
    pub(super) async fn release_replaced_emulator_sessions(&self) {
        let replaced = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replaced_emulator_sessions
            .clone();
        for session in &replaced {
            tracing::warn!("ended an emulator session: another virtual device took over its port");
            if let Some(bridge) = self.phone_bridge() {
                bridge
                    .release_thread_control(&session.device_id, &session.thread_id)
                    .await;
                let operator_paused = self
                    .inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .paused_devices
                    .contains(&(session.host_id.clone(), session.device_id.clone()));
                if !operator_paused {
                    bridge.clear_ephemeral_pause(&session.device_id).await;
                }
            }
            if let Err(err) = self.flush_agent_sessions(&session.thread_id).await {
                tracing::warn!(
                    code = err.code,
                    "could not release a replaced emulator session"
                );
            }
        }
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replaced_emulator_sessions
            .retain(|s| !replaced.contains(s));
    }

    /// Asks the emulator itself, right before it is shut down, whether it is still the one GOAT listed. `Ok(false)`
    /// means it already left adb. Another AVD, or one that cannot be identified, is refused.
    pub(super) async fn confirm_emulator_before_shutdown(
        &self,
        ready: &LocalHostReady,
        device: &DeviceSummary,
    ) -> Result<bool, DeviceError> {
        let expected = {
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner
                .emulator_session_avds
                .iter()
                .find(|((_, host, serial), _)| *host == device.host_id && *serial == device.id)
                .map(|(_, name)| name.clone())
                .or_else(|| {
                    running_avd(std::slice::from_ref(device), &device.host_id, &device.id)
                        .map(str::to_owned)
                })
        };
        let Some(expected) = expected else {
            return Ok(true);
        };
        match self.emulator_identity(&device.id, &expected).await {
            EmulatorIdentity::Same => Ok(true),
            EmulatorIdentity::Gone => Ok(false),
            EmulatorIdentity::Replaced => {
                if let Err(err) = self.refresh(ready).await {
                    tracing::warn!(
                        code = err.code,
                        "device refresh after an emulator change failed"
                    );
                }
                Err(DeviceError::operation_failed(
                    "shutdown",
                    EMULATOR_REPLACED,
                    "Another virtual device now runs on this port, so it was left running.",
                    false,
                ))
            }
            EmulatorIdentity::Unconfirmed => Err(DeviceError::operation_failed(
                "shutdown",
                "emulator_unconfirmed",
                "The emulator did not say which virtual device it is, so it was left running. Try again in a moment.",
                true,
            )),
        }
    }

    /// Whether the emulator on `serial` is still the one the last listing named. An unnamed row has
    /// nothing to compare; one that left adb or does not answer is not confirmed.
    pub(super) async fn is_listed_emulator(&self, serial: &str) -> bool {
        let expected = {
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            running_avd(&inner.state.devices, LOCAL_DEVICE_HOST_ID, serial).map(str::to_owned)
        };
        match expected {
            Some(name) => matches!(
                self.emulator_identity(serial, &name).await,
                EmulatorIdentity::Same
            ),
            None => true,
        }
    }

    async fn emulator_identity(&self, serial: &str, expected: &str) -> EmulatorIdentity {
        let tools = self.host.android_tools();
        match tools.avd_name(serial).await {
            Some(name) if same_avd(&name, expected) => EmulatorIdentity::Same,
            Some(name) if name != serial => EmulatorIdentity::Replaced,
            _ => match tools.adb_devices().await {
                Some(entries) if !entries.iter().any(|e| e.serial == serial) => {
                    EmulatorIdentity::Gone
                }
                _ => EmulatorIdentity::Unconfirmed,
            },
        }
    }
}
