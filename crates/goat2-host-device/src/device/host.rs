//! Seam between `DeviceService` and the processes behind it.
//!
//! `LocalDeviceHost` (the `expo-device-hub` child) is the production implementation.
//! `test_support::FakeDeviceHost` runs an in-process fake hub so the service, the hub proxy,
//! WebRTC signalling, media tickets and session release are tested without a simulator.

use std::collections::BTreeSet;

use async_trait::async_trait;

use super::android_tools::{AndroidTools, SystemAndroidTools};
use super::local_host::{LocalDeviceHost, LocalHostReady};
use super::toolchain::{DeviceToolKind, ensure_device_hub, platform_availability};
use super::{
    DeviceError, DeviceHostDiagnostics, DeviceHostStatus, DeviceHostSummary, DevicePlatform,
    DevicePlatformAvailability, DeviceSummary, emulator_port, operations,
};

/// Progress callback for host start phases (`installing`, `starting`) with an optional detail line.
pub type HostPhaseFn<'a> = &'a (dyn Fn(DeviceHostStatus, Option<String>) + Send + Sync);

/// Everything `DeviceService` needs from the machine that runs the device hub.
#[async_trait]
pub trait DeviceHost: Send + Sync + 'static {
    /// Loopback HTTP client used to call the hub (list, boot, attach, shutdown, screenshot).
    fn http(&self) -> &reqwest::Client;
    fn diagnostics(&self) -> DeviceHostDiagnostics;
    fn platform_availability(&self, platform: DevicePlatform) -> DevicePlatformAvailability;
    async fn summary(&self) -> DeviceHostSummary;
    /// Origin of the running hub, `None` while it is not running.
    async fn hub_origin(&self) -> Option<String>;
    /// Start the hub if needed (installing it first) and return its endpoint.
    async fn ensure_ready(&self, on_phase: HostPhaseFn<'_>) -> Result<LocalHostReady, DeviceError>;
    async fn stop_hub(&self);
    async fn shutdown(&self);
    async fn install_tool(&self, tool: DeviceToolKind) -> Result<(), DeviceError>;
    /// The Android tools GOAT reads next to the hub's own device list.
    fn android_tools(&self) -> &dyn AndroidTools {
        &SystemAndroidTools
    }
    /// UDIDs of the iOS Simulators running now, from `simctl`; `None` when it could not be asked.
    async fn booted_simulators(&self) -> Option<BTreeSet<String>> {
        operations::booted_simulators().await
    }
    /// Boot `device` through the hub at `origin`; returns the running id (an emulator's serial). `listed` is the
    /// device list the boot was decided on (running emulators hold their console ports).
    async fn boot_device(
        &self,
        origin: &str,
        host_id: &str,
        device: &DeviceSummary,
        listed: &[DeviceSummary],
    ) -> Result<String, DeviceError> {
        let _ = listed;
        operations::boot_device(self.http(), origin, host_id, device).await
    }
}

#[async_trait]
impl DeviceHost for LocalDeviceHost {
    fn http(&self) -> &reqwest::Client {
        LocalDeviceHost::http(self)
    }

    fn diagnostics(&self) -> DeviceHostDiagnostics {
        LocalDeviceHost::diagnostics(self)
    }

    fn platform_availability(&self, platform: DevicePlatform) -> DevicePlatformAvailability {
        platform_availability(platform)
    }

    async fn summary(&self) -> DeviceHostSummary {
        LocalDeviceHost::summary(self).await
    }

    async fn hub_origin(&self) -> Option<String> {
        LocalDeviceHost::hub_origin(self).await
    }

    async fn ensure_ready(&self, on_phase: HostPhaseFn<'_>) -> Result<LocalHostReady, DeviceError> {
        LocalDeviceHost::ensure_ready(self, on_phase).await
    }

    async fn stop_hub(&self) {
        LocalDeviceHost::stop_hub(self).await;
    }

    async fn shutdown(&self) {
        LocalDeviceHost::shutdown(self).await;
    }

    async fn install_tool(&self, tool: DeviceToolKind) -> Result<(), DeviceError> {
        match tool {
            DeviceToolKind::Hub => ensure_device_hub(self.data_dir()).await.map(|_| ()),
            // External agent CLI is retired; keep wire-level update requests as clean no-ops.
            DeviceToolKind::Agent => Ok(()),
        }
    }

    /// An Android emulator boots on a console port GOAT checked first (#6553): the hub boots it when its own pick
    /// binds (as before), GOAT starts it on another port when that pick does not, and no usable port is a refusal
    /// naming every port tried and why.
    async fn boot_device(
        &self,
        origin: &str,
        host_id: &str,
        device: &DeviceSummary,
        listed: &[DeviceSummary],
    ) -> Result<String, DeviceError> {
        if device.platform != DevicePlatform::Android || device.physical {
            return operations::boot_device(self.http(), origin, host_id, device).await;
        }
        let avd = if device.name.is_empty() {
            device.id.as_str()
        } else {
            device.name.as_str()
        };
        let used = emulator_port::used_console_ports(
            listed
                .iter()
                .filter(|d| d.host_id == host_id)
                .map(|d| d.id.as_str()),
        );
        let plan = || emulator_port::plan_console_port(avd, &used, emulator_port::bind_probe);
        let port = match plan() {
            Ok(emulator_port::ConsolePort::Hub(_)) => {
                return operations::boot_device(self.http(), origin, host_id, device).await;
            }
            Ok(emulator_port::ConsolePort::Own(_)) => {
                let boot = self.direct_boot_lock().lock().await;
                // Again under the lock: an emulator GOAT started meanwhile holds the port it chose.
                match plan() {
                    Ok(emulator_port::ConsolePort::Hub(_)) => {
                        drop(boot);
                        return operations::boot_device(self.http(), origin, host_id, device).await;
                    }
                    Ok(emulator_port::ConsolePort::Own(port)) => (port, boot),
                    Err(message) => return Err(DeviceError::boot_failed("launch_failed", message)),
                }
            }
            Err(message) => return Err(DeviceError::boot_failed("launch_failed", message)),
        };
        let (port, _boot) = port;
        let extra_args = self.emulator_extra_args().await;
        let state_dir = super::toolchain::device_state_dir(self.data_dir());
        let _ = std::fs::create_dir_all(&state_dir);
        let log = state_dir.join(format!("emulator-{port}.log"));
        emulator_port::start_emulator_on_port(avd, port, extra_args.as_deref(), &log).await
    }
}
