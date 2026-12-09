//! The owner's side of Remote Phone Use (`screen.phone({ host })`, S6 / 6C-3): which of this
//! machine's phones an agent on another machine may use. Simulators and emulators by default;
//! physical phones only after this machine's owner turned on `remoteAgentPhysicalDevices` here
//! (local `POST /api/device/configure`; never from another machine or an agent).

use goat2_contracts::remote_phone::RemoteDeviceClass;

use super::config::save_persisted_config;
use super::{DeviceError, DevicePlatform, DeviceService, DeviceSummary, LOCAL_DEVICE_HOST_ID};

/// A row is virtual only when the device service says so **and** its id has a simulator or
/// emulator's shape, so a physical phone a driver misreports still fails closed.
fn looks_virtual(row: &DeviceSummary) -> bool {
    if row.physical {
        return false;
    }
    match row.platform {
        DevicePlatform::Android => row.id.starts_with("emulator-"),
        DevicePlatform::Ios => uuid::Uuid::try_parse(&row.id).is_ok() && row.id.len() == 36,
    }
}

impl DeviceService {
    /// Whether this machine's owner lets agents on other machines use its physical phones.
    pub fn remote_agent_physical_devices(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .remote_agent_physical_devices
    }

    /// Sets [Self::remote_agent_physical_devices]. Turning it off takes effect in memory before the
    /// save (a failed save stays off); turning it on is saved first.
    pub async fn set_remote_agent_physical_devices(
        &self,
        allowed: bool,
    ) -> Result<(), DeviceError> {
        let _save = self.config_save_lock.lock().await;
        let next = {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !allowed {
                guard.config.remote_agent_physical_devices = false;
            }
            let mut next = guard.config.clone();
            next.remote_agent_physical_devices = allowed;
            next
        };
        save_persisted_config(&self.data_dir, &next).await?;
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .config
            .remote_agent_physical_devices = allowed;
        Ok(())
    }

    /// The booted simulator or emulator a remote `screen.phone({ host })` without a deviceId gets:
    /// never a physical phone, whatever the owner's switch says.
    pub async fn remote_default_virtual_device(&self) -> Option<String> {
        let state = self.state().await;
        state
            .devices
            .iter()
            .find(|row| row.booted && looks_virtual(row))
            .map(|row| row.id.clone())
    }

    /// How a remote agent's call may treat `device_id` (an alias such as an AVD name resolves first).
    pub async fn remote_phone_class(&self, device_id: &str) -> RemoteDeviceClass {
        let state = self.state().await;
        let resolved = self.resolve_device_alias(LOCAL_DEVICE_HOST_ID, device_id);
        let rows: Vec<&DeviceSummary> = state
            .devices
            .iter()
            .filter(|d| {
                d.id.eq_ignore_ascii_case(device_id) || d.id.eq_ignore_ascii_case(&resolved)
            })
            .collect();
        if rows.is_empty() {
            RemoteDeviceClass::Unknown
        } else if rows.iter().all(|row| looks_virtual(row)) {
            RemoteDeviceClass::Virtual
        } else {
            RemoteDeviceClass::Physical {
                remote_allowed: self.remote_agent_physical_devices(),
            }
        }
    }
}
