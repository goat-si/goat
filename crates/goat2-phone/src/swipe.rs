use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use crate::cover::{CoverElement, parse_cover_elements};
use crate::engine::default_sidecar_capabilities;
use crate::protocol::{
    BoundingBox, CommandReceipt, LiveInputEvent, PhoneError, Platform, SnapshotId, SwipeMotion,
};
use serde_json::{Value, json};

use crate::SwipeRequest;

#[derive(Debug, Clone)]
pub(crate) struct CachedObservationGuard {
    pub generation: u64,
    pub snapshot_id: Option<SnapshotId>,
    pub platform: Option<Platform>,
    pub foreground_bundle: Option<String>,
    pub locked: Option<bool>,
    pub secure_screen_detected: bool,
    pub secure_boxes: Vec<BoundingBox>,
    /// True when `elements` was a well-formed array and every secure element in it carried finite
    /// bounds, so `secure_boxes` lists every secure element of that screen. A probe without this
    /// cannot prove an earlier secure box is gone.
    pub secure_boxes_complete: bool,
    pub orientation: Option<String>,
    pub os_version: Option<String>,
    /// The snapshot's elements for the `target_covered` recheck; `None` when the tree was
    /// partial or unreadable.
    pub cover_elements: Option<Arc<Vec<CoverElement>>>,
    /// True only when this observation passed host multi-surface leak screening
    /// (`detect_sensitive_surface_leak`) with no sensitive secondary surfaces present.
    pub surface_screened: bool,
    /// Monotonic timestamp when this interactive observation was confirmed.
    pub observed_at: Option<std::time::Instant>,
    /// True once any mutating action has been dispatched (not refused unsent) since this
    /// observation was confirmed.
    pub mutated_since_observe: bool,
    /// Monotonic timestamp of the most recent confirmed live foreground verification
    /// (`observe`, `probe_foreground`, or `observe_background`) on this device.
    pub foreground_verified_at: Option<std::time::Instant>,
}

/// Returns `true` when the closed line segment `(x0, y0) -> (x1, y1)` intersects `b`
/// (covering both endpoints and any interior crossing via Liang-Barsky slab clipping).
pub(crate) fn segment_intersects_box(x0: f64, y0: f64, x1: f64, y1: f64, b: &BoundingBox) -> bool {
    if ![x0, y0, x1, y1, b.x, b.y, b.width, b.height]
        .iter()
        .all(|v| v.is_finite())
        || b.width <= 0.0
        || b.height <= 0.0
    {
        return false;
    }
    let min_x = b.x;
    let max_x = b.x + b.width;
    let min_y = b.y;
    let max_y = b.y + b.height;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (start, delta, min_v, max_v) in [(x0, dx, min_x, max_x), (y0, dy, min_y, max_y)] {
        if delta == 0.0 {
            if start < min_v || start > max_v {
                return false;
            }
        } else {
            let a = (min_v - start) / delta;
            let c = (max_v - start) / delta;
            t0 = t0.max(a.min(c));
            t1 = t1.min(a.max(c));
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

pub(crate) fn parse_cached_observation(receipt: &CommandReceipt) -> CachedObservationGuard {
    let locked = receipt.detail.get("locked").and_then(Value::as_bool);
    let secure_screen_detected = receipt
        .detail
        .get("secureScreenDetected")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (secure_boxes, secure_boxes_complete) = parse_secure_boxes(&receipt.detail);
    let orientation = receipt
        .detail
        .get("orientation")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let foreground_bundle = receipt
        .detail
        .get("foregroundBundle")
        .or_else(|| receipt.detail.get("foreground_bundle"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let platform = receipt
        .detail
        .get("platform")
        .and_then(|v| serde_json::from_value::<Platform>(v.clone()).ok());
    let os_version = extract_reported_os_version(&receipt.detail);
    CachedObservationGuard {
        generation: 0,
        snapshot_id: receipt.snapshot_id.clone(),
        platform,
        foreground_bundle,
        locked,
        secure_screen_detected,
        secure_boxes,
        secure_boxes_complete,
        orientation,
        os_version,
        cover_elements: parse_cover_elements(&receipt.detail).map(Arc::new),
        surface_screened: false,
        observed_at: None,
        mutated_since_observe: false,
        foreground_verified_at: None,
    }
}

/// Bounds of every secure element (`isSecure` or `is_secure` true) in an observation, and whether
/// that list is complete: `truncated` and `elementsMalformed` are absent or `false`, every entry is
/// an object carrying a boolean `isSecure` or `is_secure` (no null, no other type), and every
/// secure element has finite bounds. Anything else could hide a secure element.
fn parse_secure_boxes(detail: &Value) -> (Vec<BoundingBox>, bool) {
    let explicitly_false = |key: &str| matches!(detail.get(key), None | Some(Value::Bool(false)));
    let Some(items) = detail.get("elements").and_then(Value::as_array) else {
        return (Vec::new(), false);
    };
    let mut complete = explicitly_false("truncated") && explicitly_false("elementsMalformed");
    let mut boxes = Vec::new();
    for el in items {
        let Some(fields) = el.as_object() else {
            complete = false;
            continue;
        };
        let mut secure = false;
        let mut flagged = false;
        for key in ["isSecure", "is_secure"] {
            match fields.get(key) {
                None => {}
                Some(Value::Bool(b)) => {
                    flagged = true;
                    secure |= *b;
                }
                Some(_) => complete = false,
            }
        }
        if !flagged {
            complete = false;
        }
        if !secure {
            continue;
        }
        let parsed = el.get("bounds").and_then(|b| {
            let field = |key: &str| b.get(key)?.as_f64().filter(|v| v.is_finite());
            Some(BoundingBox {
                x: field("x")?,
                y: field("y")?,
                width: field("width")?,
                height: field("height")?,
            })
        });
        match parsed {
            Some(b) => boxes.push(b),
            None => complete = false,
        }
    }
    (boxes, complete)
}

fn is_generic_os_version(version: &str) -> bool {
    let trimmed = version.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("android")
        || trimmed.eq_ignore_ascii_case("ios")
        || trimmed.eq_ignore_ascii_case("unknown")
}

fn extract_reported_os_version(obj: &Value) -> Option<String> {
    for key in [
        "osVersion",
        "os_version",
        "androidVersion",
        "android_version",
    ] {
        if let Some(raw) = obj.get(key).and_then(Value::as_str)
            && !is_generic_os_version(raw)
        {
            return Some(raw.trim().to_owned());
        }
    }
    if let Some(api) = obj
        .get("apiLevel")
        .or_else(|| obj.get("api_level"))
        .and_then(Value::as_u64)
    {
        return Some(format!("API {api}"));
    }
    None
}

/// Synchronizes a sidecar `describe_summary` payload with the latest observed orientation and
/// reported `osVersion` per device (SIM-11 / AND-10), and ensures `android_emulator` capabilities
/// are surfaced alongside `physical_android`.
pub(crate) fn apply_cached_observation_to_describe(
    summary: &mut Value,
    requested_device_id: Option<&str>,
    cached: &BTreeMap<String, CachedObservationGuard>,
) {
    let Some(root) = summary.as_object_mut() else {
        return;
    };

    let sync_device = |dev: &mut Value| {
        let Some(dev_obj) = dev.as_object_mut() else {
            return;
        };
        let dev_id = dev_obj
            .get("deviceId")
            .or_else(|| dev_obj.get("device_id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let obs = dev_id.as_deref().and_then(|id| cached.get(id));
        if let Some(obs) = obs {
            if let Some(ref orient) = obs.orientation {
                dev_obj.insert("orientation".to_owned(), Value::String(orient.clone()));
            }
            if let Some(locked) = obs.locked {
                dev_obj.insert("locked".to_owned(), Value::Bool(locked));
            }
        }
        let current_generic = dev_obj
            .get("osVersion")
            .and_then(Value::as_str)
            .is_none_or(is_generic_os_version);
        if current_generic {
            let better = obs
                .and_then(|o| o.os_version.clone())
                .or_else(|| extract_reported_os_version(&Value::Object(dev_obj.clone())));
            if let Some(ver) = better {
                dev_obj.insert("osVersion".to_owned(), Value::String(ver));
            }
        }
    };

    if let Some(devices) = root.get_mut("devices").and_then(Value::as_array_mut) {
        for dev in devices {
            sync_device(dev);
        }
    }
    if let Some(dev) = root.get_mut("device") {
        sync_device(dev);
    }
    if let Some(id) = requested_device_id
        && let Some(obs) = cached.get(id)
        && let Some(ref orient) = obs.orientation
        && root.contains_key("orientation")
    {
        root.insert("orientation".to_owned(), Value::String(orient.clone()));
    }

    if let Some(caps) = root
        .get_mut("driverCapabilities")
        .and_then(Value::as_array_mut)
    {
        let has_android_emu = caps
            .iter()
            .any(|c| c.get("platform").and_then(Value::as_str) == Some("android_emulator"));
        if !has_android_emu
            && let Some(emu_cap) = default_sidecar_capabilities()
                .into_iter()
                .find(|c| c.platform == Platform::AndroidEmulator)
        {
            caps.push(json!(emu_cap));
        }
    }
}

pub(crate) fn swipe_error_code(err: &PhoneError) -> &'static str {
    match err {
        PhoneError::PolicyDenied { code, .. } => crate::refusal::policy_denied_code(code),
        PhoneError::Busy { code, .. } => {
            crate::refusal::transient_busy_code(code).unwrap_or("device_busy")
        }
        PhoneError::TaintedSession { .. } => "tainted_session",
        PhoneError::ControlLocked(_) => "control_locked",
        PhoneError::StaleControlEpoch { .. } => "stale_control_epoch",
        PhoneError::StaleSnapshot { .. } => "stale_snapshot",
        PhoneError::DeviceNotFound(_) => "device_not_found",
        PhoneError::InvalidArgument(_) => "invalid_argument",
        PhoneError::Transport(_) => "transport_error",
        PhoneError::SecretScopeMismatch { .. } => "secret_scope_mismatch",
        PhoneError::SecretNotFound(_) => "secret_not_found",
        PhoneError::SecretUnavailable(_) => "secret_unavailable",
        PhoneError::Unimplemented(_) => "unimplemented",
    }
}

pub(crate) fn build_paced_swipe_events(
    request: &SwipeRequest,
    duration_ms: u64,
) -> Vec<(Duration, LiveInputEvent)> {
    let steps = ((duration_ms / 16).clamp(4, 240)) as usize;
    let duration = Duration::from_millis(duration_ms);
    let mut events = Vec::with_capacity(steps + 5);
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        let eased = match request.motion {
            SwipeMotion::Flick => t,
            SwipeMotion::Place => 1.0 - (1.0 - t).powi(3),
        };
        let x = request.start_x + (request.end_x - request.start_x) * eased;
        let y = request.start_y + (request.end_y - request.start_y) * eased;
        events.push((
            duration.mul_f64(t),
            LiveInputEvent::TouchMove {
                contact_id: 1,
                x,
                y,
            },
        ));
    }
    if request.motion == SwipeMotion::Place {
        for settle in 1..=4u32 {
            let due = duration + Duration::from_millis(30 * u64::from(settle));
            events.push((
                due,
                LiveInputEvent::TouchMove {
                    contact_id: 1,
                    x: request.end_x,
                    y: request.end_y,
                },
            ));
        }
    }
    let end_due = if request.motion == SwipeMotion::Place {
        duration + Duration::from_millis(120)
    } else {
        duration
    };
    events.push((
        end_due,
        LiveInputEvent::TouchEnd {
            contact_id: 1,
            x: request.end_x,
            y: request.end_y,
        },
    ));
    events
}
