//! Why `device.open` refuses a paused device.

use super::{ErrorCode, SurfaceResult};

pub(super) const SIDECAR_TRANSITION: &str = "sidecar_transition";

/// The refusal for a paused device. It blames a person only when one is known to have paused it.
pub(super) fn device_paused_error(device_id: &str, source: Option<&str>) -> SurfaceResult {
    let why = match source {
        Some(SIDECAR_TRANSITION) => {
            "is paused because the emulator, the simulator or its connection was interrupted. No person is known to have paused it. GOAT ends this pause once the device works and shows no secure screen: call device.open again in a moment. If it stays paused, ask the person to press Resume in the Device panel."
        }
        Some("operator" | "emergency_stop") => {
            "is paused by the person (emergency stop or Pause in the Device panel). Stop device actions and wait until they resume it; only a person can resume a device."
        }
        Some("human_takeover") => {
            "is paused because a person is using it. Stop device actions and wait until they resume it; only a person can resume a device."
        }
        _ => {
            "is paused, and GOAT does not know by whom. Treat it as a person's pause: stop device actions and wait until a person presses Resume in the Device panel."
        }
    };
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "device_paused",
        format!("Device {device_id} {why}"),
        source == Some(SIDECAR_TRANSITION),
    )
}
