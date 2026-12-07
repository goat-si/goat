use std::time::Duration;

use crate::protocol::{
    BoundingBox, CommandReceipt, LiveInputEvent, PhoneError, SnapshotId, SwipeMotion,
};
use serde_json::Value;

use crate::SwipeRequest;

#[derive(Debug, Clone)]
pub(crate) struct CachedObservationGuard {
    pub snapshot_id: Option<SnapshotId>,
    pub locked: Option<bool>,
    pub secure_screen_detected: bool,
    pub secure_boxes: Vec<BoundingBox>,
}

pub(crate) fn point_in_box(x: f64, y: f64, b: &BoundingBox) -> bool {
    b.width > 0.0
        && b.height > 0.0
        && x >= b.x
        && x <= b.x + b.width
        && y >= b.y
        && y <= b.y + b.height
}

pub(crate) fn parse_cached_observation(receipt: &CommandReceipt) -> CachedObservationGuard {
    let locked = receipt.detail.get("locked").and_then(Value::as_bool);
    let secure_screen_detected = receipt
        .detail
        .get("secureScreenDetected")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let secure_boxes = receipt
        .detail
        .get("elements")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|el| el.get("isSecure").and_then(Value::as_bool) == Some(true))
                .filter_map(|el| {
                    let b = el.get("bounds")?;
                    Some(BoundingBox {
                        x: b.get("x")?.as_f64()?,
                        y: b.get("y")?.as_f64()?,
                        width: b.get("width")?.as_f64()?,
                        height: b.get("height")?.as_f64()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    CachedObservationGuard {
        snapshot_id: receipt.snapshot_id.clone(),
        locked,
        secure_screen_detected,
        secure_boxes,
    }
}

pub(crate) fn swipe_error_code(err: &PhoneError) -> &'static str {
    match err {
        PhoneError::PolicyDenied { .. } => "policy_denied",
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
                contact_id: 0,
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
                    contact_id: 0,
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
            contact_id: 0,
            x: request.end_x,
            y: request.end_y,
        },
    ));
    events
}
