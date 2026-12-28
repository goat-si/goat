//! Pure wire/type mapping helpers for [`super::native_backend::NativeRustIosBackend`].

use goat2_phone::{
    ActionEffect, CommandReceipt, CommandVerdict, DeviceDescriptor, DigitizerEdge, LiveInputEvent,
    Orientation as PhoneOrientation, PhoneError, SwipeMotion, SwipeRequest,
};
use serde_json::Value;

use super::{
    DeviceClass, ElementSource, ForegroundState, NormalizedBox, ObservedElement, Orientation,
    PhysicalDeviceInfo, PhysicalIosError, PhysicalLiveTouchEvent, TransportKind, validate_udid,
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct CachedViewport {
    pub(crate) point_width: f64,
    pub(crate) point_height: f64,
    pub(crate) scale: f64,
    pub(crate) device_class: DeviceClass,
}

impl CachedViewport {
    pub(crate) fn for_class(device_class: DeviceClass, scale: f64) -> Self {
        let (point_width, point_height) = match device_class {
            DeviceClass::Iphone => (393.0, 852.0),
            DeviceClass::Ipad => (834.0, 1194.0),
        };
        let valid_scale = scale.is_finite() && scale > 0.0;
        Self {
            point_width,
            point_height,
            scale: if valid_scale {
                scale
            } else {
                PhysicalDeviceInfo::default_scale_for(device_class)
            },
            device_class,
        }
    }

    pub(crate) fn oriented_points(self, orientation: Orientation) -> (f64, f64) {
        match orientation {
            Orientation::LandscapeLeft | Orientation::LandscapeRight => {
                (self.point_height, self.point_width)
            }
            Orientation::Portrait | Orientation::PortraitUpsideDown => {
                (self.point_width, self.point_height)
            }
        }
    }
}

pub(crate) fn edge_swipe_request(canonical_button: &str, w: f64, h: f64) -> Option<SwipeRequest> {
    let (sx, sy, ex, ey, duration_ms, motion, edge) = match canonical_button {
        "app-switcher" => (
            0.5,
            0.99,
            0.5,
            0.55,
            400,
            SwipeMotion::Place,
            DigitizerEdge::Bottom,
        ),
        "control-center" => (
            0.88,
            0.01,
            0.88,
            0.35,
            220,
            SwipeMotion::Flick,
            DigitizerEdge::Top,
        ),
        "notification-center" => (
            0.35,
            0.01,
            0.35,
            0.45,
            250,
            SwipeMotion::Flick,
            DigitizerEdge::Top,
        ),
        _ => return None,
    };
    Some(SwipeRequest {
        start_x: sx * w,
        start_y: sy * h,
        end_x: ex * w,
        end_y: ey * h,
        duration_ms,
        motion,
        edge,
    })
}

pub(crate) fn classify_descriptor(desc: &DeviceDescriptor) -> DeviceClass {
    if desc.name.to_ascii_lowercase().contains("ipad") {
        DeviceClass::Ipad
    } else {
        DeviceClass::Iphone
    }
}

pub(crate) fn map_orientation(orientation: PhoneOrientation) -> Orientation {
    match orientation {
        PhoneOrientation::Portrait => Orientation::Portrait,
        PhoneOrientation::LandscapeRight => Orientation::LandscapeRight,
        PhoneOrientation::PortraitUpsideDown => Orientation::PortraitUpsideDown,
        PhoneOrientation::LandscapeLeft => Orientation::LandscapeLeft,
    }
}

pub(crate) fn descriptor_to_info(desc: DeviceDescriptor) -> PhysicalDeviceInfo {
    let device_class = classify_descriptor(&desc);
    let product_type = match device_class {
        DeviceClass::Ipad => "iPad",
        DeviceClass::Iphone => "iPhone",
    }
    .to_owned();
    let transport = if desc.transport.to_ascii_lowercase().contains("wifi") {
        TransportKind::Wifi
    } else {
        TransportKind::Usb
    };
    let (scale_factor, scale_factor_estimated) = PhysicalDeviceInfo::resolve_scale(
        (desc.scale_factor.is_finite() && desc.scale_factor > 0.0).then_some(desc.scale_factor),
        device_class,
    );
    PhysicalDeviceInfo {
        udid: validate_udid(&desc.device_id).unwrap_or(desc.device_id),
        name: desc.name,
        product_type,
        device_class,
        ios_version: desc.os_version,
        transport,
        paired_wifi: matches!(transport, TransportKind::Wifi),
        locked: desc.locked,
        developer_mode: None,
        paused: false,
        allow_control: false,
        orientation: map_orientation(desc.orientation),
        scale_factor,
        scale_factor_estimated: desc.scale_factor_estimated || scale_factor_estimated,
        host_id: (!desc.host_id.is_empty()).then_some(desc.host_id),
        wifi_host: None,
    }
}

pub(crate) fn foreground_from_detail(detail: &Value) -> ForegroundState {
    let banners = detail
        .get("banners")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect::<Vec<_>>())
        .unwrap_or_default();
    let locked = detail
        .get("locked")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| banners.contains(&"device_locked"));
    let incoming_call_detected = detail
        .pointer("/pixelGuard/incomingCallDetected")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || banners
            .iter()
            .any(|b| matches!(*b, "incoming_call" | "incoming_call_detected"));
    let top_banner_detected = detail
        .pointer("/pixelGuard/topBannerDetected")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || banners
            .iter()
            .any(|b| matches!(*b, "top_banner" | "top_banner_detected"));
    ForegroundState {
        bundle_id: detail
            .get("foregroundBundle")
            .and_then(Value::as_str)
            .map(str::to_owned),
        locked,
        incoming_call_detected,
        top_banner_detected,
        observed_bundle_ids: vec![],
    }
}

pub(crate) fn orientation_from_detail(detail: &Value) -> Orientation {
    detail
        .get("orientation")
        .and_then(|v| serde_json::from_value::<PhoneOrientation>(v.clone()).ok())
        .map(map_orientation)
        .unwrap_or(Orientation::Portrait)
}

/// `true` only when the observation explicitly reports `locked: false` and carries no
/// `device_locked` banner. Pixels (observe images, screenshots) are released only then, so an
/// unknown lock state fails closed.
pub(crate) fn lock_known_unlocked(detail: &Value) -> bool {
    let locked_banner = detail
        .get("banners")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|b| b.as_str() == Some("device_locked")));
    detail.get("locked").and_then(Value::as_bool) == Some(false) && !locked_banner
}

pub(crate) fn elements_from_detail(
    detail: &Value,
    point_w: f64,
    point_h: f64,
) -> Vec<ObservedElement> {
    let Some(items) = detail.get("elements").and_then(Value::as_array) else {
        return Vec::new();
    };
    let (w, h) = (point_w.max(1.0), point_h.max(1.0));
    items
        .iter()
        .filter_map(|v| serde_json::from_value::<goat2_phone::ObservedElement>(v.clone()).ok())
        .map(|el| {
            let x = (el.bounds.x / w).clamp(0.0, 1.0);
            let y = (el.bounds.y / h).clamp(0.0, 1.0);
            let width = (el.bounds.width / w).clamp(0.0, 1.0 - x);
            let height = (el.bounds.height / h).clamp(0.0, 1.0 - y);
            ObservedElement {
                ref_id: el.element_ref.ref_id,
                label: el.label,
                // A secure field's value never leaves the backend, even if a driver sent one.
                text: if el.is_secure { None } else { el.value },
                role: Some(el.role),
                bbox: NormalizedBox {
                    x,
                    y,
                    width,
                    height,
                },
                center: [x + width / 2.0, y + height / 2.0],
                source: ElementSource::Ax,
                confidence: None,
            }
        })
        .collect()
}

pub(crate) fn to_live_input_event(
    event: PhysicalLiveTouchEvent,
    w: f64,
    h: f64,
) -> Result<LiveInputEvent, PhysicalIosError> {
    Ok(match event {
        PhysicalLiveTouchEvent::TouchBegin {
            contact_id,
            x,
            y,
            edge,
            ..
        } => LiveInputEvent::TouchBegin {
            contact_id,
            x: x * w,
            y: y * h,
            edge: parse_digitizer_edge(edge.as_deref())?,
        },
        PhysicalLiveTouchEvent::TouchMove {
            contact_id, x, y, ..
        } => LiveInputEvent::TouchMove {
            contact_id,
            x: x * w,
            y: y * h,
        },
        PhysicalLiveTouchEvent::TouchEnd {
            contact_id, x, y, ..
        } => LiveInputEvent::TouchEnd {
            contact_id,
            x: x * w,
            y: y * h,
        },
        PhysicalLiveTouchEvent::TouchCancel { contact_id } => {
            LiveInputEvent::TouchCancel { contact_id }
        }
    })
}

pub(crate) fn parse_digitizer_edge(raw: Option<&str>) -> Result<DigitizerEdge, PhysicalIosError> {
    match raw.map(str::trim).unwrap_or("") {
        "" => Ok(DigitizerEdge::None),
        s if s.eq_ignore_ascii_case("none") => Ok(DigitizerEdge::None),
        s if s.eq_ignore_ascii_case("top") => Ok(DigitizerEdge::Top),
        s if s.eq_ignore_ascii_case("left") => Ok(DigitizerEdge::Left),
        s if s.eq_ignore_ascii_case("bottom") => Ok(DigitizerEdge::Bottom),
        s if s.eq_ignore_ascii_case("right") => Ok(DigitizerEdge::Right),
        _ => Err(PhysicalIosError::InvalidInput(
            "invalid live touch edge".into(),
        )),
    }
}

pub(crate) fn map_live_effect(
    res: Result<ActionEffect, PhoneError>,
) -> Result<(), PhysicalIosError> {
    match res {
        Ok(ActionEffect::Done) => Ok(()),
        Ok(ActionEffect::NotSent) => Err(PhysicalIosError::ControlDisabled),
        Ok(ActionEffect::Unknown) => Err(PhysicalIosError::UpstreamError(
            "live touch effect unknown".into(),
        )),
        Err(err) => Err(map_phone_error(err)),
    }
}

pub(crate) fn map_phone_error(err: PhoneError) -> PhysicalIosError {
    match err {
        PhoneError::DeviceNotFound(_) | PhoneError::Disconnected { .. } => {
            PhysicalIosError::NotFound
        }
        PhoneError::InvalidArgument(msg) => PhysicalIosError::InvalidInput(msg),
        PhoneError::StaleSnapshot { .. } | PhoneError::TaintedSession { .. } => {
            PhysicalIosError::StaleScreen
        }
        PhoneError::StaleControlEpoch { .. } | PhoneError::StalePauseEpoch { .. } => {
            PhysicalIosError::DevicePaused
        }
        PhoneError::ControlLocked(msg) => {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("paused") || lower.contains("emergency") {
                PhysicalIosError::DevicePaused
            } else if lower.contains("incoming call") {
                PhysicalIosError::IncomingCallActive
            } else if lower.contains("lockscreen") || lower.contains("secure screen") {
                PhysicalIosError::DeviceLocked
            } else {
                PhysicalIosError::ControlDisabled
            }
        }
        PhoneError::PolicyDenied { code, .. } if code == "launch_rejected" => {
            PhysicalIosError::LaunchRejected
        }
        PhoneError::PolicyDenied { code, reason }
            if goat2_phone::is_developer_mode_disabled_error(&code, &reason) =>
        {
            PhysicalIosError::DeveloperModeDisabled
        }
        PhoneError::PolicyDenied { code, .. }
            if matches!(code.as_str(), "blocked_bundle" | "hard_denied_app") =>
        {
            PhysicalIosError::BlockedBundle
        }
        PhoneError::PolicyDenied { code, .. } if code == "control_disabled" => {
            PhysicalIosError::ControlDisabled
        }
        PhoneError::PolicyDenied { code, .. }
            if matches!(
                code.as_str(),
                "incoming_call_active" | "active_call_in_progress"
            ) =>
        {
            PhysicalIosError::IncomingCallActive
        }
        PhoneError::PolicyDenied { code, .. }
            if matches!(
                code.as_str(),
                "device_locked" | "secure_screen_detected" | "secure_screen_active"
            ) =>
        {
            PhysicalIosError::DeviceLocked
        }
        PhoneError::PolicyDenied { code, reason }
            if matches!(code.as_str(), "target_covered" | "target_disabled") =>
        {
            if reason.trim().is_empty() {
                PhysicalIosError::UpstreamError(code)
            } else {
                PhysicalIosError::UpstreamError(format!("{code}: {reason}"))
            }
        }
        PhoneError::PolicyDenied { .. }
        | PhoneError::SecretScopeMismatch { .. }
        | PhoneError::SecretNotFound(_)
        | PhoneError::SecretUnavailable(_) => PhysicalIosError::Forbidden,
        PhoneError::Busy { .. } => PhysicalIosError::DeviceBusy,
        PhoneError::Unimplemented(msg) | PhoneError::Transport(msg) => {
            PhysicalIosError::UpstreamError(msg)
        }
    }
}

pub(crate) fn map_receipt_error(receipt: &CommandReceipt) -> Result<(), PhysicalIosError> {
    if receipt.verdict == CommandVerdict::Confirmed {
        return Ok(());
    }
    match receipt.error_code.as_deref() {
        Some("device_not_found") => Err(PhysicalIosError::NotFound),
        Some("invalid_argument") => Err(PhysicalIosError::InvalidInput("invalid argument".into())),
        Some("stale_snapshot" | "tainted_session") => Err(PhysicalIosError::StaleScreen),
        Some("device_paused" | "control_paused" | "stale_control_epoch") => {
            Err(PhysicalIosError::DevicePaused)
        }
        Some("control_locked" | "privacy_curtain_active") => Err(PhysicalIosError::ControlDisabled),
        Some("device_locked" | "secure_screen_active") => Err(PhysicalIosError::DeviceLocked),
        Some("incoming_call_active") => Err(PhysicalIosError::IncomingCallActive),
        Some("launch_rejected") => Err(PhysicalIosError::LaunchRejected),
        Some("blocked_bundle" | "hard_denied_app") => Err(PhysicalIosError::BlockedBundle),
        Some("policy_denied") => {
            let subcode = receipt
                .detail
                .get("code")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|c| !c.is_empty());
            match subcode {
                Some("blocked_bundle" | "hard_denied_app") => {
                    return Err(PhysicalIosError::BlockedBundle);
                }
                Some("control_disabled") => return Err(PhysicalIosError::ControlDisabled),
                Some("incoming_call_active" | "active_call_in_progress") => {
                    return Err(PhysicalIosError::IncomingCallActive);
                }
                Some("device_locked" | "secure_screen_detected" | "secure_screen_active") => {
                    return Err(PhysicalIosError::DeviceLocked);
                }
                _ => {}
            }
            let code = subcode.unwrap_or("policy_denied");
            let reason = receipt
                .detail
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|r| !r.is_empty());
            Err(PhysicalIosError::UpstreamError(match reason {
                Some(reason) => format!("{code}: {reason}"),
                None => code.to_owned(),
            }))
        }
        Some(code)
            if receipt.effect == ActionEffect::NotSent
                && goat2_phone::is_developer_mode_disabled_code(code) =>
        {
            Err(PhysicalIosError::DeveloperModeDisabled)
        }
        Some(code) if goat2_phone::is_transient_busy_code(code) => {
            Err(PhysicalIosError::DeviceBusy)
        }
        // Keep the device side's reason (`detail.reason`, e.g. a transport error's text) with the
        // code; `PhysicalIosError::public_detail` sanitizes it before anyone sees it (#6351).
        other => {
            let code = other.unwrap_or("command_failed");
            let reason = receipt
                .detail
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|reason| !reason.is_empty());
            if receipt.effect == ActionEffect::NotSent
                && reason.is_some_and(goat2_phone::is_developer_mode_disabled_text)
            {
                return Err(PhysicalIosError::DeveloperModeDisabled);
            }
            Err(PhysicalIosError::UpstreamError(match reason {
                Some(reason) => format!("{code}: {reason}"),
                None => code.to_owned(),
            }))
        }
    }
}

/// [`map_receipt_error`] for an observation: a refusal by the privacy curtain is
/// `privacy_curtain_active` there, not `control_disabled` (#6351).
pub(crate) fn map_observe_receipt_error(receipt: &CommandReceipt) -> Result<(), PhysicalIosError> {
    if receipt.verdict != CommandVerdict::Confirmed
        && receipt.error_code.as_deref() == Some("privacy_curtain_active")
    {
        return Err(PhysicalIosError::PrivacyCurtainActive);
    }
    map_receipt_error(receipt)
}
