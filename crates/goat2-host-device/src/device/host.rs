//! Seam between `DeviceService` and the processes behind it.
//!
//! `LocalDeviceHost` (the `expo-device-hub` child, the lazy `agent-device` daemon and the pinned CLI) is the
//! production implementation. `test_support::FakeDeviceHost` runs an in-process fake hub and fake daemon so the
//! service, the hub proxy, WebRTC signalling, media tickets and session release are tested without a simulator.

use std::path::Path;

use async_trait::async_trait;

use super::agent::{AgentCloseResult, AgentSessionTarget, close_agent_session_via_cli};
use super::local_host::{
    AgentDaemonEndpoint, LocalDeviceHost, LocalHostAgentReady, LocalHostReady,
};
use super::toolchain::{
    DeviceToolKind, ensure_agent_device, ensure_device_hub, platform_availability,
};
use super::{
    DeviceError, DeviceHostDiagnostics, DeviceHostStatus, DeviceHostSummary, DevicePlatform,
    DevicePlatformAvailability,
};

/// Progress callback for host start phases (`installing`, `starting`) with an optional detail line.
pub type HostPhaseFn<'a> = &'a (dyn Fn(DeviceHostStatus, Option<String>) + Send + Sync);

/// Everything `DeviceService` needs from the machine that runs the device hub and agent tools.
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
    /// Start the hub and the `agent-device` daemon if needed and return both endpoints.
    async fn ensure_agent_ready(
        &self,
        on_phase: HostPhaseFn<'_>,
    ) -> Result<LocalHostAgentReady, DeviceError>;
    async fn current_agent_endpoint(&self) -> Option<AgentDaemonEndpoint>;
    async fn stop_hub(&self);
    async fn stop_agent(&self);
    async fn shutdown(&self);
    async fn install_tool(&self, tool: DeviceToolKind) -> Result<(), DeviceError>;
    /// Close one GOAT-named `agent-device` session. `authority` is the daemon endpoint captured before the
    /// flush; `issued_config` the per-project config GOAT wrote for that session's target.
    async fn close_agent_session(
        &self,
        target: &AgentSessionTarget,
        authority: Option<&AgentDaemonEndpoint>,
        issued_config: Option<&Path>,
    ) -> Result<AgentCloseResult, DeviceError>;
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

    async fn ensure_agent_ready(
        &self,
        on_phase: HostPhaseFn<'_>,
    ) -> Result<LocalHostAgentReady, DeviceError> {
        LocalDeviceHost::ensure_agent_ready(self, on_phase).await
    }

    async fn current_agent_endpoint(&self) -> Option<AgentDaemonEndpoint> {
        LocalDeviceHost::current_agent_endpoint(self).await
    }

    async fn stop_hub(&self) {
        LocalDeviceHost::stop_hub(self).await;
    }

    async fn stop_agent(&self) {
        LocalDeviceHost::stop_agent(self).await;
    }

    async fn shutdown(&self) {
        LocalDeviceHost::shutdown(self).await;
    }

    async fn install_tool(&self, tool: DeviceToolKind) -> Result<(), DeviceError> {
        match tool {
            DeviceToolKind::Hub => ensure_device_hub(self.data_dir()).await.map(|_| ()),
            DeviceToolKind::Agent => ensure_agent_device(self.data_dir()).await.map(|_| ()),
        }
    }

    async fn close_agent_session(
        &self,
        target: &AgentSessionTarget,
        authority: Option<&AgentDaemonEndpoint>,
        issued_config: Option<&Path>,
    ) -> Result<AgentCloseResult, DeviceError> {
        close_agent_session_via_cli(self.data_dir(), target, authority, issued_config).await
    }
}
