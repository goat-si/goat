//! Sidecar-backed physical iOS compatibility handle and fail-closed observation capture decoder.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::SidecarTransport;
use crate::protocol::{
    CommandReceipt, CommandVerdict, LockStateReport, Observation, ObserveCapture, ObservedElement,
    PhoneError, redact_secure_element_values,
};

/// Lightweight sidecar-backed physical iOS helper returned by
/// [`crate::Goat2PhoneAdapter::physical_ios_driver`] for API compatibility with
/// `goat2-host-device`'s `NativeRustIosBackend`.
#[derive(Debug, Clone)]
pub struct PhysicalIosSidecarHandle {
    transport: Arc<SidecarTransport>,
}

impl PhysicalIosSidecarHandle {
    pub(crate) fn new(transport: Arc<SidecarTransport>) -> Self {
        Self { transport }
    }

    /// Requests an observation capture (including optional PNG screenshot) from the sidecar.
    ///
    /// The daemon reads `includeImage` and returns the PNG as `screenshotBase64` in the receipt
    /// detail. Secure element values are always redacted. The PNG is released only from a
    /// confirmed receipt that explicitly reports `locked: false`, `secureScreenDetected: false`
    /// and `privacyCurtainActive: false` and lists no secure element (the daemon's own rule);
    /// anything missing or contradictory drops it.
    pub async fn observe_capture(
        &self,
        device_id: &str,
        include_screenshot: bool,
    ) -> Result<ObserveCapture, PhoneError> {
        let val = self
            .transport
            .call_result(
                "observe",
                json!({
                    "deviceId": device_id,
                    "includeImage": include_screenshot,
                    "includeScreenshot": include_screenshot,
                }),
            )
            .await?;
        let receipt: CommandReceipt = serde_json::from_value(val)
            .map_err(|e| PhoneError::Transport(format!("invalid observe_capture response: {e}")))?;
        observe_capture_from_receipt(receipt, include_screenshot)
    }

    /// Best-effort keep-awake trigger (no-op unless sidecar is active).
    pub fn start_keep_awake(&self, _device_id: &str, _interval: Option<Duration>) {}

    /// Stops keep-awake on the target device via the sidecar when active.
    pub async fn stop_keep_awake(&self, _device_id: &str) -> Result<(), PhoneError> {
        Ok(())
    }
}

/// Builds an [`ObserveCapture`] from a daemon `observe` receipt (see
/// [`PhysicalIosSidecarHandle::observe_capture`] for the fail-closed rules).
pub(crate) fn observe_capture_from_receipt(
    receipt: CommandReceipt,
    include_screenshot: bool,
) -> Result<ObserveCapture, PhoneError> {
    use base64::Engine as _;
    if receipt.verdict != CommandVerdict::Confirmed {
        return Err(PhoneError::Transport(format!(
            "observe_capture not confirmed ({})",
            receipt.error_code.as_deref().unwrap_or("no error code")
        )));
    }
    let mut detail = receipt.detail;
    let screenshot_b64 = detail
        .as_object_mut()
        .and_then(|obj| obj.remove("screenshotBase64"));
    let flag_false =
        |detail: &Value, key: &str| detail.get(key).and_then(Value::as_bool) == Some(false);
    let explicitly_clear =
        flag_false(&detail, "secureScreenDetected") && flag_false(&detail, "privacyCurtainActive");
    // Judge the raw element list and password/mask metadata before redaction rewrites anything:
    // direct capture does not run host pixel redaction, so any secure element, password signal,
    // masked region, or malformed metadata withholds pixels fail-closed.
    let elements_malformed = detail
        .get("elementsMalformed")
        .is_some_and(|v| !v.is_null() && v.as_bool() != Some(false));
    let password_signal_active = detail
        .get("hasPasswordField")
        .is_some_and(|v| !v.is_null() && v.as_bool() != Some(false));
    let masked_regions_active = detail
        .get("maskedRegions")
        .is_some_and(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty));
    let elements_clear = !elements_malformed
        && !password_signal_active
        && !masked_regions_active
        && detail
            .get("elements")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().all(|item| {
                    serde_json::from_value::<ObservedElement>(item.clone())
                        .is_ok_and(|el| !el.is_secure)
                })
            });
    redact_secure_element_values(&mut detail);
    let lock_state = match detail.get("locked").and_then(Value::as_bool) {
        Some(true) => LockStateReport::Locked,
        Some(false) => LockStateReport::Unlocked,
        None => LockStateReport::Unknown,
    };
    let mut observation = serde_json::from_value::<Observation>(detail).map_err(|e| {
        PhoneError::Transport(format!("observe_capture missing observation payload: {e}"))
    })?;
    observation.redact_secure_values();
    let screenshot_png = if include_screenshot
        && lock_state == LockStateReport::Unlocked
        && explicitly_clear
        && elements_clear
        && !observation.secure_screen_detected
    {
        screenshot_b64
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok())
            .filter(|png| png.starts_with(b"\x89PNG\r\n\x1a\n"))
    } else {
        None
    };
    Ok(ObserveCapture {
        observation,
        lock_state,
        screenshot_png,
    })
}
