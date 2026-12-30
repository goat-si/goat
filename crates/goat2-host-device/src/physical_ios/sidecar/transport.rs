//! Authenticated loopback HTTP and WebSocket transport for [`SidecarBackend`].

use super::super::tailnet::TAILNET_RECHECK_AFTER;
use super::super::{
    InstalledAppInfo, PhysicalDeviceInfo, PhysicalIosError, SidecarWsEndpoint, TransportKind,
    validate_udid,
};
use super::{SidecarBackend, SidecarResult, WifiEndpoint, normalize_stream_format, unavailable};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Requests that only end something on the phone.
const ENDS_CONTROL: &[&str] = &["release-hid", "stop-media-stream", "close-tunnel"];

#[derive(serde::Deserialize)]
struct DevicesWire {
    devices: Vec<DiscoveredDevice>,
}

#[derive(serde::Deserialize)]
struct DiscoveredDevice {
    #[serde(flatten)]
    info: PhysicalDeviceInfo,
    #[serde(default, rename = "pairingRequired")]
    pairing_required: bool,
}

#[derive(serde::Deserialize)]
pub(super) struct AppsWire {
    pub(super) apps: Vec<InstalledAppInfo>,
}

fn map_sidecar_error_code(code: &str) -> PhysicalIosError {
    use PhysicalIosError as E;
    match code {
        "not_found" => E::NotFound,
        "invalid_input" | "invalid_request" => E::InvalidInput("Invalid input".into()),
        "unauthorized" => E::Unauthorized,
        "forbidden" => E::Forbidden,
        "operator_only" => E::OperatorOnly,
        "control_disabled" => E::ControlDisabled,
        "device_paused" => E::DevicePaused,
        "blocked_bundle" => E::BlockedBundle,
        "device_locked" => E::DeviceLocked,
        "foreground_unknown" => E::ForegroundUnknown,
        "incoming_call_active" => E::IncomingCallActive,
        "stale_screen" => E::StaleScreen,
        "control_lock_held" => E::ControlLockHeld,
        "unsupported_ios_version" => E::UnsupportedIosVersion,
        "sensor_conflict_9022" => E::SensorConflict9022,
        "remote_vpn_blocked" => E::RemoteVpnBlocked,
        "pairing_required" => E::PairingRequired,
        "wifi_unavailable" => E::WifiUnavailable,
        "sidecar_unavailable" => unavailable("Sidecar unavailable"),
        "timeout" => E::Timeout,
        "device_busy" => E::DeviceBusy,
        "lock_state_unknown" => E::LockStateUnknown,
        _ => E::UpstreamError("Sidecar request failed".into()),
    }
}

impl SidecarBackend {
    /// The address to use for a device now. One of the tailnet needs the tailnet's word again.
    pub(super) async fn usable_wifi_endpoint(
        &self,
        udid: &str,
    ) -> SidecarResult<Option<WifiEndpoint>> {
        let endpoint = self.wifi_hosts().endpoint(udid);
        if let Some(endpoint) = &endpoint
            && endpoint.tailnet_port.is_some()
        {
            let host = endpoint.host.parse();
            let host = host.map_err(|_| PhysicalIosError::WifiUnavailable)?;
            if !self.tailnet.admits(host, TAILNET_RECHECK_AFTER).await {
                return Err(PhysicalIosError::WifiUnavailable);
            }
        }
        Ok(endpoint)
    }

    pub(super) async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> SidecarResult<reqwest::Response> {
        let mut endpoint = None;
        if let Some((udid, action)) = path
            .strip_prefix("/devices/")
            .and_then(|rest| rest.split_once('/'))
            && action != "pair-wifi"
        {
            endpoint = if ENDS_CONTROL.contains(&action) {
                // Letting go opens nothing, so it neither waits for the tailnet nor needs its word.
                self.wifi_hosts().endpoint(udid)
            } else {
                self.usable_wifi_endpoint(udid).await?
            };
        }
        let (port, token) = self.ensure_running().await?;
        let mut req = self
            .client
            .request(method, format!("http://127.0.0.1:{port}{path}"))
            .bearer_auth(token);
        if let Some(endpoint) = endpoint {
            req = req.header("x-goat-wifi-host", endpoint.host);
            if let Some(port) = endpoint.tailnet_port {
                req = req.header("x-goat-tailnet-port", port);
            }
        }
        if let Some(body) = body {
            req = req.json(&body);
        }
        let response = req.send().await.map_err(|e| {
            if e.is_timeout() {
                PhysicalIosError::Timeout
            } else {
                unavailable("Sidecar request failed")
            }
        })?;
        if response.status().is_success() {
            return Ok(response);
        }
        let code = response
            .json::<Value>()
            .await
            .ok()
            .and_then(|v| v.get("code").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_default();
        Err(map_sidecar_error_code(&code))
    }

    pub(super) async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> SidecarResult<T> {
        self.request(method, path, body)
            .await?
            .json()
            .await
            .map_err(|_| PhysicalIosError::UpstreamError("Invalid sidecar response".into()))
    }

    pub(super) fn device_path(udid: &str, action: &str) -> SidecarResult<String> {
        Ok(format!("/devices/{}/{action}", validate_udid(udid)?))
    }

    pub(super) async fn post_options<I: serde::Serialize, O: DeserializeOwned>(
        &self,
        udid: &str,
        action: &str,
        options: I,
    ) -> SidecarResult<O> {
        let body = serde_json::to_value(options)
            .map_err(|_| PhysicalIosError::InvalidInput("Invalid options".into()))?;
        self.json(Method::POST, &Self::device_path(udid, action)?, Some(body))
            .await
    }

    pub(super) async fn get_device_json<O: DeserializeOwned>(
        &self,
        udid: &str,
        action: &str,
    ) -> SidecarResult<O> {
        self.json(Method::GET, &Self::device_path(udid, action)?, None)
            .await
    }

    pub(super) async fn post_device(
        &self,
        udid: &str,
        action: &str,
        body: Option<Value>,
    ) -> SidecarResult<()> {
        self.request(Method::POST, &Self::device_path(udid, action)?, body)
            .await?;
        Ok(())
    }

    pub(super) async fn ws(&self, udid: &str, action: &str) -> SidecarResult<SidecarWsEndpoint> {
        self.ws_with_query(udid, action, None).await
    }

    async fn ws_with_query(
        &self,
        udid: &str,
        action: &str,
        query: Option<&str>,
    ) -> SidecarResult<SidecarWsEndpoint> {
        let canonical = validate_udid(udid)?;
        let path = Self::device_path(&canonical, action)?;
        let endpoint = self.usable_wifi_endpoint(&canonical).await?;
        let (port, bearer_token) = self.ensure_running().await?;
        let url = match query {
            Some(q) if !q.is_empty() => format!("ws://127.0.0.1:{port}{path}?{q}"),
            _ => format!("ws://127.0.0.1:{port}{path}"),
        };
        Ok(SidecarWsEndpoint {
            url,
            bearer_token,
            tailnet_port: endpoint.as_ref().and_then(|e| e.tailnet_port),
            wifi_host: endpoint.map(|e| e.host),
        })
    }

    pub async fn stream_ws_endpoint_with_format(
        &self,
        udid: &str,
        format: Option<&str>,
    ) -> SidecarResult<SidecarWsEndpoint> {
        let fmt = normalize_stream_format(format)?;
        let query = match fmt {
            "hvcc" => None,
            "annexb" => Some("format=annexb"),
            "mjpeg" => Some("format=mjpeg"),
            _ => None,
        };
        self.ws_with_query(udid, "stream.hevc", query).await
    }

    pub(super) async fn discover_devices(
        &self,
        stream_for: Option<&str>,
    ) -> SidecarResult<Vec<PhysicalDeviceInfo>> {
        let devices = self
            .json::<DevicesWire>(Method::GET, "/devices", None)
            .await?
            .devices;
        // Follow the same transport preference as prefer_usb, using this response only.
        if let Some(id) = stream_for
            && devices
                .iter()
                .filter(|d| d.info.udid.eq_ignore_ascii_case(id))
                .min_by_key(|d| d.info.transport != TransportKind::Usb)
                .is_some_and(|d| d.pairing_required)
        {
            return Err(PhysicalIosError::PairingRequired);
        }
        Ok(devices.into_iter().map(|d| d.info).collect())
    }
}
