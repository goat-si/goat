//! Backend trait and shared transport/caller types for physical iOS backends.

use async_trait::async_trait;

use super::error::PhysicalIosError;
use super::phone_use::*;
use super::protocol::*;
use super::tailnet::VerifiedWifiHost;

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForegroundState {
    pub bundle_id: Option<String>,
    pub locked: bool,
    pub incoming_call_detected: bool,
    pub top_banner_detected: bool,
    /// Every app the backend saw on the screen, when it lists them.
    #[serde(default)]
    pub observed_bundle_ids: Vec<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairWifiResult {
    pub udid: String,
    pub paired: bool,
    pub address: Option<String>,
}

#[derive(Clone)]
pub struct SidecarWsEndpoint {
    pub url: String,
    pub bearer_token: String,
    pub wifi_host: Option<String>,
    /// Set when the address is one of the tailnet: the port the phone answers pairing on.
    pub tailnet_port: Option<u16>,
}

/// Encoded pixels and optional screen status for the relay.
pub type PhysicalScreenshot = (Vec<u8>, Option<&'static str>);

/// Set by the authenticated host route. Never deserialized from an input message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSource {
    Agent,
    Operator,
}

#[async_trait]
pub trait PhysicalIosBackend: Send + Sync {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError>;
    /// Stream discovery can report a setup failure for the selected device
    /// without making other devices disappear from ordinary discovery.
    async fn list_devices_for_stream(
        &self,
        _udid: &str,
    ) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        self.list_devices().await
    }
    /// Pre-open readiness check for `device.open` (#6351). Fails closed with
    /// [`PhysicalIosError::DeveloperModeDisabled`] when Developer Mode is known to be off.
    async fn check_open_readiness(&self, _udid: &str) -> Result<(), PhysicalIosError> {
        Ok(())
    }
    /// Returns `true` when any `SERVICE_OWNER` (`"physical-ios-service"`) lease held on `udid`
    /// is stale/owed/idle (no active human touch or in-flight input, not paused) and safe to
    /// release via CAS before an agent `claimControl`. Default fails closed (`false`).
    async fn can_reclaim_stale_service_lease(&self, _udid: &str) -> bool {
        false
    }
    async fn foreground_state(&self, udid: &str) -> Result<ForegroundState, PhysicalIosError>;
    async fn screenshot_png(&self, udid: &str) -> Result<Vec<u8>, PhysicalIosError>;
    /// The operator receives any pixels the device can supply, with advisory screen status.
    async fn operator_screenshot(
        &self,
        udid: &str,
    ) -> Result<PhysicalScreenshot, PhysicalIosError> {
        let png = self.screenshot_png(udid).await?;
        let status = match self.foreground_state(udid).await {
            Ok(fg) if !fg.locked => None,
            Ok(_) | Err(PhysicalIosError::DeviceLocked) => Some("device_locked"),
            Err(_) => Some("secure_state_unknown"),
        };
        Ok((png, status))
    }
    async fn input_foreground(
        &self,
        udid: &str,
        _source: InputSource,
    ) -> Result<ForegroundState, PhysicalIosError> {
        self.foreground_state(udid).await
    }
    async fn observe(
        &self,
        udid: &str,
        options: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError>;
    async fn wait_stable(
        &self,
        udid: &str,
        options: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError>;
    async fn wait_auth(
        &self,
        udid: &str,
        options: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError>;
    /// Address verification alone needs no prompt. Backends that can establish
    /// new USB trust must declare it so the route requires an operator.
    fn pair_wifi_requests_usb_trust(&self) -> bool {
        false
    }
    async fn pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError>;
    /// Pairs at an address that was verified. A backend refuses one of the tailnet unless it can
    /// ask for the tailnet's word again before each use, and can drop the address.
    async fn pair_verified_wifi(
        &self,
        udid: &str,
        host: Option<&VerifiedWifiHost>,
        _renew_trust: bool,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        if host.is_some_and(VerifiedWifiHost::is_tailnet) {
            return Err(PhysicalIosError::RemoteVpnBlocked);
        }
        self.pair_wifi(udid, host.map(VerifiedWifiHost::host)).await
    }
    /// Stops using the tailnet address of a device, and closes what is open to it.
    async fn forget_tailnet_host(&self, _udid: &str) -> Result<(), PhysicalIosError> {
        Ok(())
    }
    async fn list_apps(&self, udid: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError>;
    async fn springboard_icons(&self, udid: &str)
    -> Result<SpringBoardIconState, PhysicalIosError>;
    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError>;
    async fn send_input_for(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
        _source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        self.send_input(udid, command, control_epoch, orientation)
            .await
    }
    async fn send_live_touch_for(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
        _source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        self.send_live_touch(udid, event, control_epoch, orientation)
            .await
    }
    /// Low-latency 60Hz interactive touch phase (`touchBegin`/`touchMove`/`touchEnd`/`touchCancel`).
    ///
    /// Legacy backends that do not override live touch synthesize a tap on `TouchEnd` and
    /// release HID on `TouchCancel`.
    async fn send_live_touch(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        match event {
            PhysicalLiveTouchEvent::TouchBegin { .. }
            | PhysicalLiveTouchEvent::TouchMove { .. } => Ok(()),
            PhysicalLiveTouchEvent::TouchEnd { x, y, .. } => {
                self.send_input(
                    udid,
                    PhysicalInputCommand::Tap { x, y },
                    control_epoch,
                    orientation,
                )
                .await
            }
            PhysicalLiveTouchEvent::TouchCancel { .. } => self.release_hid(udid).await,
        }
    }
    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
    ) -> Result<(), PhysicalIosError>;
    /// [Self::launch_app] for an explicit caller. Backends that enforce agent-only refusals
    /// (sensitive apps, lock, wait_auth holds) override it; the default keeps agent behavior.
    async fn launch_app_for(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
        _source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        self.launch_app(udid, bundle_id, control_epoch).await
    }
    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError>;
    async fn ax_elements(&self, udid: &str) -> Result<serde_json::Value, PhysicalIosError>;
    async fn release_hid(&self, udid: &str) -> Result<(), PhysicalIosError>;
    async fn stop_media_stream(&self, udid: &str, stop_all: bool) -> Result<(), PhysicalIosError>;
    async fn close_tunnel(&self, udid: &str) -> Result<(), PhysicalIosError>;
    fn set_block_sensitive_apps(&self, _enabled: bool) {}
    fn set_protected_apps(&self, _apps: goat2_contracts::PhoneProtectedApps) {}
    fn is_privacy_curtain_active(&self, _udid: &str) -> bool {
        false
    }
    async fn pause_device(&self, _udid: &str) -> Result<(), PhysicalIosError> {
        Ok(())
    }
    async fn resume_device(&self, _udid: &str) -> Result<(), PhysicalIosError> {
        Ok(())
    }
    fn seal_shutdown(&self) {}
    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError>;
    async fn stream_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError>;
    async fn operator_stream_endpoint(
        &self,
        udid: &str,
        format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.stream_ws_endpoint_for_format(udid, format).await
    }
    /// Sidecar `/stream.hevc` endpoint for a normalized wire format (`hvcc`, `annexb`, `mjpeg`).
    /// Backends that only speak the default format refuse the others instead of silently
    /// serving hvcc to a client that asked for something else.
    async fn stream_ws_endpoint_for_format(
        &self,
        udid: &str,
        format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        if format == "hvcc" {
            self.stream_ws_endpoint(udid).await
        } else {
            Err(PhysicalIosError::InvalidInput(
                "Unsupported stream format".into(),
            ))
        }
    }
    async fn input_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError>;
    /// Start (`enabled`) or stop the two-part keep-awake (RSD power assertions + IndigoHID
    /// idle-timer heartbeat) for one device. Returns whether keep-awake is now holding.
    async fn set_keep_awake(&self, udid: &str, enabled: bool) -> Result<bool, PhysicalIosError>;
}
