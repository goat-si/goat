//! Seam between `DeviceService` and the processes behind it.
//!
//! `LocalDeviceHost` (the `expo-device-hub` child) is the production implementation.
//! `test_support::FakeDeviceHost` runs an in-process fake hub so the service, the hub proxy,
//! WebRTC signalling, media tickets and session release are tested without a simulator.

use async_trait::async_trait;

use super::local_host::{LocalDeviceHost, LocalHostReady};
use super::toolchain::{DeviceToolKind, ensure_device_hub, platform_availability};
use super::{
    DeviceError, DeviceHostDiagnostics, DeviceHostStatus, DeviceHostSummary, DevicePlatform,
    DevicePlatformAvailability,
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
    /// Boot id of the running emulator on `serial` (new on every boot), used to stop only the
    /// emulator instance GOAT booted. `None` when it cannot be read.
    async fn emulator_boot_id(&self, serial: &str) -> Option<String> {
        super::android_adb::emulator_boot_id(serial).await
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
}
