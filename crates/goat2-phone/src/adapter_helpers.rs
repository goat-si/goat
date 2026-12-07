use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::protocol::{
    ActionEffect, BatchActionReceipt, CommandReceipt, CommandVerdict, DeviceCapabilities,
    DeviceDescriptor, DigitizerEdge, PhoneError, Platform, SwipeMotion,
};
use crate::swipe::swipe_error_code;

/// Non-fatal per-platform error recorded during [`crate::Goat2PhoneAdapter::discover_devices`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformDiscoveryError {
    pub platform: Platform,
    pub error: String,
}

/// Aggregated device discovery and capability report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDiscoveryReport {
    pub devices: Vec<DeviceDescriptor>,
    pub capabilities: Vec<DeviceCapabilities>,
    #[serde(default)]
    pub errors: Vec<PlatformDiscoveryError>,
}

/// Typed swipe request supporting 60Hz host-paced kinematics (`Flick` vs `Place`) and
/// system edge origin hints (`DigitizerEdge`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwipeRequest {
    pub start_x: f64,
    pub start_y: f64,
    pub end_x: f64,
    pub end_y: f64,
    pub duration_ms: u64,
    #[serde(default)]
    pub motion: SwipeMotion,
    #[serde(default)]
    pub edge: DigitizerEdge,
}

/// Selects the preferred default phone target from a discovered list.
///
/// Prefers live/unlocked devices (`locked == Some(false)`) over booted-but-locked devices
/// (`locked == Some(true)`), and prefers connected physical devices over shutdown simulators
/// (`locked == None`), preserving discovery order within each tier.
pub fn select_preferred_device_id(devices: &[DeviceDescriptor]) -> Option<String> {
    devices
        .iter()
        .enumerate()
        .min_by_key(|(idx, d)| {
            let tier = match (d.locked, d.platform) {
                (Some(false), Platform::PhysicalIos | Platform::PhysicalAndroid) => 0u8,
                (Some(false), _) => 1u8,
                (Some(true), Platform::PhysicalIos | Platform::PhysicalAndroid) => 2u8,
                (Some(true), _) => 3u8,
                (None, Platform::PhysicalIos | Platform::PhysicalAndroid) => 4u8,
                (None, _) => 5u8,
            };
            (tier, *idx)
        })
        .map(|(_, d)| d.device_id.clone())
}

pub(crate) fn sidecar_error_receipt(
    method: &str,
    err: &PhoneError,
    is_mutating: bool,
) -> CommandReceipt {
    if is_mutating && matches!(err, PhoneError::Transport(_)) {
        return CommandReceipt {
            verdict: CommandVerdict::Unverifiable,
            effect: ActionEffect::Unknown,
            snapshot_id: None,
            error_code: Some("transport_error".to_owned()),
            nothing_sent: false,
            detail: json!({
                "method": method,
                "reason": err.to_string(),
            }),
        };
    }
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some(swipe_error_code(err).to_owned()),
        nothing_sent: true,
        detail: json!({
            "method": method,
            "reason": err.to_string(),
        }),
    }
}

/// Clears secure element values in every receipt of a batch (each step may be an observe).
pub(crate) fn redact_batch_receipts(batch: &mut BatchActionReceipt) {
    for receipt in &mut batch.receipts {
        crate::protocol::redact_secure_element_values(&mut receipt.detail);
    }
}
