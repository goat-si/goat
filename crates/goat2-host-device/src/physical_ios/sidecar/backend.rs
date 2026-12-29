//! [`PhysicalIosBackend`] trait implementation for [`SidecarBackend`].

use super::super::{
    ForegroundState, InputSource, InstalledAppInfo, ObserveOptions, ObserveResult, Orientation,
    PairWifiResult, PhysicalDeviceInfo, PhysicalInputCommand, PhysicalIosBackend, PhysicalIosError,
    PhysicalLiveTouchEvent, SidecarWsEndpoint, SpringBoardIconState, VerifiedWifiHost,
    WaitAuthOptions, WaitAuthResult, WaitStableOptions, WaitStableResult, validate_bundle_id,
    validate_lan_wifi_host, validate_udid,
};
use super::normalize::normalize_sidecar_input_command;
use super::transport::AppsWire;
use super::{LiveTouchOrigin, SidecarBackend, SidecarResult, WifiEndpoint, unavailable};
use async_trait::async_trait;
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

#[async_trait]
impl PhysicalIosBackend for SidecarBackend {
    async fn list_devices(&self) -> SidecarResult<Vec<PhysicalDeviceInfo>> {
        self.discover_devices(None).await
    }

    async fn list_devices_for_stream(&self, udid: &str) -> SidecarResult<Vec<PhysicalDeviceInfo>> {
        self.discover_devices(Some(udid)).await
    }

    async fn foreground_state(&self, udid: &str) -> SidecarResult<ForegroundState> {
        self.get_device_json(udid, "foreground").await
    }

    async fn screenshot_png(&self, udid: &str) -> SidecarResult<Vec<u8>> {
        Ok(self
            .request(Method::GET, &Self::device_path(udid, "screenshot")?, None)
            .await?
            .bytes()
            .await
            .map_err(|_| PhysicalIosError::UpstreamError("Invalid sidecar response".into()))?
            .to_vec())
    }

    async fn observe(&self, udid: &str, options: ObserveOptions) -> SidecarResult<ObserveResult> {
        self.post_options(udid, "observe", options).await
    }

    async fn wait_stable(
        &self,
        udid: &str,
        options: WaitStableOptions,
    ) -> SidecarResult<WaitStableResult> {
        self.post_options(udid, "wait-stable", options).await
    }

    async fn wait_auth(
        &self,
        udid: &str,
        options: WaitAuthOptions,
    ) -> SidecarResult<WaitAuthResult> {
        self.post_options(udid, "wait-auth", options).await
    }

    fn pair_wifi_requests_usb_trust(&self) -> bool {
        true
    }

    async fn pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> SidecarResult<PairWifiResult> {
        let host = wifi_host.map(VerifiedWifiHost::lan).transpose()?;
        self.pair_verified_wifi(udid, host.as_ref(), false).await
    }

    async fn pair_verified_wifi(
        &self,
        udid: &str,
        host: Option<&VerifiedWifiHost>,
        renew_trust: bool,
    ) -> SidecarResult<PairWifiResult> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PairWire {
            #[serde(flatten)]
            result: PairWifiResult,
            #[serde(default)]
            tailnet_port: Option<u16>,
        }
        let canonical = validate_udid(udid)?;
        let tailnet = host.is_some_and(VerifiedWifiHost::is_tailnet);
        let asked = host.map(VerifiedWifiHost::host);
        let body = json!({"wifiHost": asked, "tailnet": tailnet, "renewTrust": renew_trust});
        let path = Self::device_path(&canonical, "pair-wifi")?;
        let wire: PairWire = self.json(Method::POST, &path, Some(body)).await?;
        let PairWire {
            result,
            tailnet_port,
        } = wire;
        if tailnet {
            // Only the bridge knows that this device answered, and where.
            let answered = result.paired
                && result.udid.eq_ignore_ascii_case(&canonical)
                && result.address.as_deref() == asked;
            let (Some(host), Some(port), true) = (asked, tailnet_port, answered) else {
                return Err(PhysicalIosError::UpstreamError(
                    "The bridge did not verify this device at that address".into(),
                ));
            };
            let endpoint = WifiEndpoint {
                host: host.to_owned(),
                tailnet_port: Some(port),
            };
            self.wifi_hosts().insert_endpoint(canonical, endpoint);
        } else if result.paired
            && let Some(addr) = result.address.as_deref().or(asked)
            && validate_lan_wifi_host(addr).is_ok()
        {
            self.set_wifi_host(canonical, addr.to_owned());
        }
        Ok(result)
    }

    async fn forget_tailnet_host(&self, udid: &str) -> SidecarResult<()> {
        self.wifi_hosts().forget_tailnet(udid);
        if self.live_running_endpoint().is_some() {
            // A request without the address makes the bridge drop it and close the tunnel to it.
            self.post_device(udid, "release-hid", None).await?;
        }
        Ok(())
    }

    async fn list_apps(&self, udid: &str) -> SidecarResult<Vec<InstalledAppInfo>> {
        Ok(self.get_device_json::<AppsWire>(udid, "apps").await?.apps)
    }

    async fn springboard_icons(&self, udid: &str) -> SidecarResult<SpringBoardIconState> {
        self.get_device_json(udid, "icons").await
    }

    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
    ) -> SidecarResult<()> {
        self.send_input_for(
            udid,
            command,
            control_epoch,
            orientation,
            InputSource::Agent,
        )
        .await
    }

    async fn send_input_for(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
        source: InputSource,
    ) -> SidecarResult<()> {
        let normalized = normalize_sidecar_input_command(command);
        let command = serde_json::to_value(normalized)
            .map_err(|_| PhysicalIosError::InvalidInput("Invalid input".into()))?;
        let (operator, block_sensitive, protected_apps) = self.input_policy_fields(source);
        let body = json!({
            "command": command,
            "operatorInput": operator,
            "controlEpoch": control_epoch,
            "blockSensitiveApps": block_sensitive,
            "protectedApps": protected_apps,
            "orientation": orientation.hid_rotation(),
        });
        self.post_device(udid, "input", Some(body)).await
    }

    async fn send_live_touch(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
    ) -> SidecarResult<()> {
        self.send_live_touch_for(udid, event, control_epoch, orientation, InputSource::Agent)
            .await
    }

    async fn send_live_touch_for(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
        source: InputSource,
    ) -> SidecarResult<()> {
        let canonical = validate_udid(udid)?;
        match event {
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id, x, y, ..
            } => {
                self.live_touches().insert(
                    (canonical, contact_id),
                    LiveTouchOrigin {
                        x,
                        y,
                        started_at: Instant::now(),
                    },
                );
                Ok(())
            }
            PhysicalLiveTouchEvent::TouchMove { .. } => Ok(()),
            PhysicalLiveTouchEvent::TouchEnd {
                contact_id, x, y, ..
            } => {
                let start = self.live_touches().remove(&(canonical, contact_id));
                let cmd = match start {
                    Some(origin) if (x - origin.x).hypot(y - origin.y) >= 0.015 => {
                        let duration_ms =
                            origin.started_at.elapsed().as_millis().clamp(60, 2_000) as u64;
                        PhysicalInputCommand::Swipe {
                            x1: origin.x,
                            y1: origin.y,
                            x2: x,
                            y2: y,
                            duration_ms,
                        }
                    }
                    _ => PhysicalInputCommand::Tap { x, y },
                };
                self.send_input_for(udid, cmd, control_epoch, orientation, source)
                    .await
            }
            PhysicalLiveTouchEvent::TouchCancel { contact_id } => {
                self.live_touches().remove(&(canonical, contact_id));
                self.release_hid(udid).await
            }
        }
    }

    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
    ) -> SidecarResult<()> {
        self.launch_app_for(udid, bundle_id, control_epoch, InputSource::Agent)
            .await
    }

    async fn launch_app_for(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
        source: InputSource,
    ) -> SidecarResult<()> {
        let (operator, block_sensitive, protected_apps) = self.input_policy_fields(source);
        let body = json!({
            "bundleId": validate_bundle_id(bundle_id)?,
            "controlEpoch": control_epoch,
            "blockSensitiveApps": block_sensitive,
            "protectedApps": protected_apps,
            "operatorInput": operator,
        });
        self.post_device(udid, "launch", Some(body)).await
    }

    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError> {
        let Some((port, token)) = self.live_running_endpoint() else {
            return Ok(());
        };
        let path = Self::device_path(udid, "revoke-control")?;
        let ack = self
            .client
            .post(format!("http://127.0.0.1:{port}{path}"))
            .bearer_auth(token)
            .json(&json!({"controlEpoch": epoch}))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|resp| resp.status().is_success());
        if !ack {
            let _ = self.stop_sidecar().await;
            return Err(unavailable(
                "Sidecar failed to acknowledge revocation and was fenced",
            ));
        }
        Ok(())
    }

    async fn ax_elements(&self, udid: &str) -> SidecarResult<Value> {
        self.get_device_json(udid, "ax").await
    }

    async fn release_hid(&self, udid: &str) -> SidecarResult<()> {
        self.post_device(udid, "release-hid", None).await
    }

    async fn stop_media_stream(&self, udid: &str, stop_all: bool) -> SidecarResult<()> {
        self.post_device(
            udid,
            "stop-media-stream",
            Some(json!({"stopAll": stop_all})),
        )
        .await
    }

    async fn close_tunnel(&self, udid: &str) -> SidecarResult<()> {
        self.post_device(udid, "close-tunnel", None).await
    }

    fn set_protected_apps(&self, apps: goat2_contracts::PhoneProtectedApps) {
        *self.protected_apps() = apps;
    }

    fn set_block_sensitive_apps(&self, enabled: bool) {
        self.block_sensitive_apps.store(enabled, Ordering::Release);
    }

    fn seal_shutdown(&self) {
        self.seal_shutdown_inner();
    }

    async fn stop_sidecar(&self) -> SidecarResult<()> {
        self.stop_sidecar_inner().await
    }

    async fn stream_ws_endpoint(&self, udid: &str) -> SidecarResult<SidecarWsEndpoint> {
        self.ws(udid, "stream.hevc").await
    }

    async fn stream_ws_endpoint_for_format(
        &self,
        udid: &str,
        format: &'static str,
    ) -> SidecarResult<SidecarWsEndpoint> {
        self.stream_ws_endpoint_with_format(udid, Some(format))
            .await
    }

    async fn input_ws_endpoint(&self, udid: &str) -> SidecarResult<SidecarWsEndpoint> {
        self.ws(udid, "input").await
    }

    async fn set_keep_awake(&self, udid: &str, enabled: bool) -> SidecarResult<bool> {
        #[derive(serde::Deserialize)]
        struct KeepAwakeWire {
            active: bool,
        }
        let path = Self::device_path(udid, "keep-awake")?;
        if !enabled && self.live_running_endpoint().is_none() {
            // Releasing must never cold-start a stopped sidecar: a stopped sidecar already
            // dropped its RSD connections, and with them every power assertion it held.
            return Ok(false);
        }
        let wire: KeepAwakeWire = self
            .json(Method::POST, &path, Some(json!({"enabled": enabled})))
            .await?;
        Ok(wire.active)
    }
}
