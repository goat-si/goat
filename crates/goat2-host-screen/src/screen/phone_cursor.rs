//! Live-mirroring cursor telemetry for phone automation (`screen.phone()`).
//!
//! Emits [`ScreenTargetKind::Phone`] cursor events with canonical target ID `phone:<deviceId>`
//! while enforcing strict fail-closed privacy guarantees:
//! - Never caches or emits coordinates for `isSecure` elements, locked screens, secure screens,
//!   active privacy curtains, or `PhoneFillSecret` / `PhoneFillLogin` calls.
//! - Pins `ScreenTargetRef.generation = 1` so `ScreenCursorPhases::paused` hides are never dropped
//!   by `PhoneObserve`'s rising `targetRef.generation`, while `ScreenCursorPhases`'s internal
//!   `published_floor` guarantees monotonic wire generations across pause/resume cycles.
//! - Never fabricates hardcoded device dimensions: coordinates, target bounds, and swipe trails
//!   are normalized only against an explicit observe viewport or an exact un-reencoded PNG IHDR
//!   plus trusted `scale_factor`. When viewport geometry is unavailable, positionless action
//!   pills (`Looking`, `Clicking`, `Typing`, `Swiping`, `Navigating`) still stream honestly.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    AgentCursorAction, AgentCursorBounds, AgentCursorPoint, AgentCursorTrail, ThreadId,
};
use goat2_phone::BoundingBox;
use serde_json::Value;

use crate::cursor::{
    CallKey, CursorHideReason, CursorPointMeta, HostCallGuard, ScreenCursorPhases,
    ScreenTargetKind, ScreenTargetRef,
};
use crate::screen::app_port::AppImage;
use crate::screen::phone_port::{PhoneBatchCursorObserver, PhoneCursorBatchHook, PhoneMethod};

const MAX_CACHED_DEVICES: usize = 64;
const MAX_CACHED_ELEMENTS: usize = 512;
const PHONE_CURSOR_REF_GENERATION: u64 = 1;

/// Canonical phone cursor target ID matching `isPhoneCursorTargetId` and
/// `extractPhoneDeviceIdFromCursorTargetId` in `@goat2/client`.
pub(crate) fn phone_cursor_target_id(device_id: &str) -> String {
    format!("phone:{}", device_id.trim())
}

/// Builds a pinned-generation [`ScreenTargetRef`] for a phone device.
pub(crate) fn phone_cursor_ref(
    thread_id: &ThreadId,
    run_id: &str,
    turn_id: &str,
    device_id: &str,
) -> ScreenTargetRef {
    ScreenTargetRef {
        thread_id: thread_id.clone(),
        id: phone_cursor_target_id(device_id),
        kind: ScreenTargetKind::Phone,
        environment_id: thread_id.as_str().to_owned(),
        run_id: run_id.to_owned(),
        turn_id: turn_id.to_owned(),
        generation: PHONE_CURSOR_REF_GENERATION,
    }
}

/// Maps a [`PhoneMethod`] to its live-mirroring action badge, if any.
pub(crate) fn phone_call_action(method: PhoneMethod) -> Option<AgentCursorAction> {
    match method {
        PhoneMethod::PhoneObserve
        | PhoneMethod::PhoneWaitFor
        | PhoneMethod::PhoneWaitGone
        | PhoneMethod::PhoneWaitStable => Some(AgentCursorAction::Looking),
        PhoneMethod::PhoneTap => Some(AgentCursorAction::Clicking),
        PhoneMethod::PhoneType | PhoneMethod::PhonePress | PhoneMethod::PhonePressKey => {
            Some(AgentCursorAction::Typing)
        }
        PhoneMethod::PhoneSwipe
        | PhoneMethod::PhoneScrollUntilVisible
        | PhoneMethod::PhonePinch
        | PhoneMethod::PhoneRotate => Some(AgentCursorAction::Swiping),
        PhoneMethod::PhoneOpenApp => Some(AgentCursorAction::Navigating),
        PhoneMethod::PhoneBind
        | PhoneMethod::PhoneDescribe
        | PhoneMethod::PhoneClaimControl
        | PhoneMethod::PhoneReleaseControl
        | PhoneMethod::PhoneReleaseHid
        | PhoneMethod::PhoneEmergencyStop
        | PhoneMethod::PhoneFillSecret
        | PhoneMethod::PhoneFillLogin
        | PhoneMethod::PhoneWaitAuth
        | PhoneMethod::PhoneBatch => None,
    }
}

/// Returns true for privacy-sensitive or control-yield methods that must NEVER call
/// `phases.track_with_action` (they hide/pause the cursor directly instead).
pub(crate) fn is_privacy_or_control_excluded(method: PhoneMethod) -> bool {
    matches!(
        method,
        PhoneMethod::PhoneFillSecret
            | PhoneMethod::PhoneFillLogin
            | PhoneMethod::PhoneWaitAuth
            | PhoneMethod::PhoneReleaseControl
            | PhoneMethod::PhoneReleaseHid
            | PhoneMethod::PhoneEmergencyStop
    )
}

/// Maps a phone refusal/error code to `(CursorHideReason, purge_cached_geometry)`.
pub(crate) fn hide_reason_for_error_code(code: &str) -> Option<(CursorHideReason, bool)> {
    match code {
        "privacy_curtain_active"
        | "secure_target_required"
        | "secure_screen_detected"
        | "secure_screen_active"
        | "secure_element_blocked"
        | "secure_field_requires_fill_secret"
        | "wait_auth_pending"
        | "wait_inconclusive" => Some((CursorHideReason::Private, true)),
        "device_locked" => Some((CursorHideReason::ScreenLocked, true)),
        "human_input_active"
        | "control_paused"
        | "device_paused"
        | "emergency_stopped"
        | "computer_use_emergency_stopped"
        | "phone_emergency_stopped"
        | "control_locked"
        | "stale_control_epoch" => Some((CursorHideReason::Takeover, false)),
        "tainted_session" => Some((CursorHideReason::Takeover, true)),
        _ => None,
    }
}

/// Result of ingesting a `PhoneObserve` reply into [`PhoneCursorCache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObservePrivacyOutcome {
    Clean,
    Unclean,
    Hide(CursorHideReason),
}

#[derive(Debug, Clone, Default)]
struct DeviceBindMeta {
    platform: Option<String>,
    scale_factor: Option<f64>,
    scale_estimated: bool,
}

#[derive(Debug, Clone)]
struct DeviceObserveEntry {
    snapshot_id: Option<String>,
    orientation: Option<String>,
    viewport: Option<(f64, f64)>,
    elements: HashMap<String, BoundingBox>,
}

/// Per-thread bounded cache of non-secure phone element geometry and viewport metadata.
/// Lives on `Bindings` and is cleared on every turn transition.
#[derive(Debug, Default)]
pub(crate) struct PhoneCursorCache {
    order: VecDeque<String>,
    meta: HashMap<String, DeviceBindMeta>,
    entries: HashMap<String, DeviceObserveEntry>,
}

fn normalize_device_key(device_id: &str) -> String {
    device_id.trim().to_ascii_uppercase()
}

fn valid_positive_pair(w: f64, h: f64) -> Option<(f64, f64)> {
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

fn extract_explicit_viewport(value: &Value) -> Option<(f64, f64)> {
    for (wk, hk) in [
        ("viewportWidth", "viewportHeight"),
        ("viewport_width", "viewport_height"),
        ("screenWidth", "screenHeight"),
        ("screen_width", "screen_height"),
        ("pointWidth", "pointHeight"),
        ("point_width", "point_height"),
    ] {
        if let (Some(w), Some(h)) = (
            value.get(wk).and_then(Value::as_f64),
            value.get(hk).and_then(Value::as_f64),
        ) && let Some(pair) = valid_positive_pair(w, h)
        {
            return Some(pair);
        }
    }
    for container in ["viewport", "screenSize", "screen_size", "geometry"] {
        let Some(obj) = value.get(container) else {
            continue;
        };
        for (wk, hk) in [
            ("pointWidth", "pointHeight"),
            ("point_width", "point_height"),
            ("width", "height"),
        ] {
            if let (Some(w), Some(h)) = (
                obj.get(wk).and_then(Value::as_f64),
                obj.get(hk).and_then(Value::as_f64),
            ) && let Some(pair) = valid_positive_pair(w, h)
            {
                return Some(pair);
            }
        }
    }
    None
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(f64, f64)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[0..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    valid_positive_pair(f64::from(width), f64::from(height))
}

fn viewport_from_png(
    value: &Value,
    image: Option<&AppImage>,
    meta: Option<&DeviceBindMeta>,
) -> Option<(f64, f64)> {
    let img = image?;
    if img.mime_type != "image/png" {
        return None;
    }
    if value.get("imageReencoded").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let (img_w, img_h) = parse_png_dimensions(&img.bytes)?;
    let platform = value
        .get("platform")
        .and_then(Value::as_str)
        .or_else(|| meta.and_then(|m| m.platform.as_deref()))
        .map(str::to_ascii_lowercase);
    let bounds_in_pixels = value
        .get("boundsInPixels")
        .or_else(|| value.get("bounds_in_pixels"))
        .and_then(Value::as_bool);
    match platform.as_deref() {
        Some("physical_ios" | "ios_simulator") => {
            let m = meta?;
            if m.scale_estimated {
                return None;
            }
            let scale = m.scale_factor?;
            if !scale.is_finite() || scale <= 1.0 {
                return None;
            }
            valid_positive_pair(img_w / scale, img_h / scale)
        }
        Some("physical_android" | "android_emulator") => {
            let scale_is_one = meta
                .and_then(|m| m.scale_factor)
                .is_some_and(|s| s.is_finite() && s > 0.0 && s <= 1.0);
            if bounds_in_pixels == Some(true) || scale_is_one {
                Some((img_w, img_h))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn extract_element_ref_id(item: &Value) -> Option<&str> {
    let nested = item.get("elementRef").or_else(|| item.get("element_ref"));
    nested
        .and_then(|n| {
            n.get("refId")
                .or_else(|| n.get("ref_id"))
                .or_else(|| n.get("ref"))
        })
        .or_else(|| item.get("refId"))
        .or_else(|| item.get("ref_id"))
        .or_else(|| item.get("ref"))
        .or_else(|| item.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn extract_element_bounds(item: &Value) -> Option<BoundingBox> {
    let b = item.get("bounds")?;
    let x = b.get("x")?.as_f64()?;
    let y = b.get("y")?.as_f64()?;
    let width = b.get("width")?.as_f64()?;
    let height = b.get("height")?.as_f64()?;
    if [x, y, width, height].iter().all(|v| v.is_finite()) && width > 0.0 && height > 0.0 {
        Some(BoundingBox {
            x,
            y,
            width,
            height,
        })
    } else {
        None
    }
}

impl PhoneCursorCache {
    fn touch_device_key(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key.to_owned());
        while self.order.len() > MAX_CACHED_DEVICES {
            if let Some(evicted) = self.order.pop_front() {
                self.meta.remove(&evicted);
                self.entries.remove(&evicted);
            }
        }
    }

    /// Captures device platform and scale factor metadata from a `PhoneBind` reply.
    pub(crate) fn record_bind(&mut self, device_id: &str, reply_value: &Value) {
        let key = normalize_device_key(device_id);
        if key.is_empty() {
            return;
        }
        let device = reply_value.get("device").unwrap_or(reply_value);
        let platform = device
            .get("platform")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let scale_factor = device
            .get("scaleFactor")
            .or_else(|| device.get("scale_factor"))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0);
        let scale_estimated = device
            .get("scaleFactorEstimated")
            .or_else(|| device.get("scale_factor_estimated"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.touch_device_key(&key);
        self.meta.insert(
            key,
            DeviceBindMeta {
                platform,
                scale_factor,
                scale_estimated,
            },
        );
    }

    /// Fail-closed ingestion of a `PhoneObserve` reply.
    /// Purges cached geometry on any locked, curtained, secure, or malformed observation.
    pub(crate) fn ingest_observe(
        &mut self,
        device_id: &str,
        reply_value: &Value,
        image: Option<&AppImage>,
    ) -> ObservePrivacyOutcome {
        let key = normalize_device_key(device_id);
        if key.is_empty() {
            return ObservePrivacyOutcome::Unclean;
        }
        let locked = reply_value.get("locked").and_then(Value::as_bool);
        let secure_screen = reply_value
            .get("secureScreenDetected")
            .and_then(Value::as_bool);
        let curtain = reply_value
            .get("privacyCurtainActive")
            .and_then(Value::as_bool);
        let malformed = reply_value
            .get("elementsMalformed")
            .and_then(Value::as_bool);

        if locked == Some(true) {
            self.entries.remove(&key);
            return ObservePrivacyOutcome::Hide(CursorHideReason::ScreenLocked);
        }
        if secure_screen == Some(true) || curtain == Some(true) {
            self.entries.remove(&key);
            return ObservePrivacyOutcome::Hide(CursorHideReason::Private);
        }
        if locked != Some(false)
            || secure_screen != Some(false)
            || curtain != Some(false)
            || malformed == Some(true)
        {
            self.entries.remove(&key);
            return ObservePrivacyOutcome::Unclean;
        }

        let orientation = reply_value
            .get("orientation")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let prior_viewport = self.entries.get(&key).and_then(|prev| {
            if prev.orientation == orientation {
                prev.viewport
            } else {
                None
            }
        });
        let meta = self.meta.get(&key);
        let viewport = extract_explicit_viewport(reply_value)
            .or_else(|| viewport_from_png(reply_value, image, meta))
            .or(prior_viewport);

        let snapshot_id = reply_value
            .get("snapshotId")
            .or_else(|| reply_value.get("snapshot_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut elements = HashMap::new();
        if let Some(items) = reply_value.get("elements").and_then(Value::as_array) {
            for item in items {
                if elements.len() >= MAX_CACHED_ELEMENTS {
                    break;
                }
                // Fail-closed: cache ONLY elements whose `isSecure` is explicitly `false`.
                let is_secure = item
                    .get("isSecure")
                    .or_else(|| item.get("is_secure"))
                    .and_then(Value::as_bool);
                if is_secure != Some(false) {
                    continue;
                }
                if let (Some(ref_id), Some(bounds)) =
                    (extract_element_ref_id(item), extract_element_bounds(item))
                {
                    elements.insert(ref_id.to_owned(), bounds);
                }
            }
        }

        self.touch_device_key(&key);
        self.entries.insert(
            key,
            DeviceObserveEntry {
                snapshot_id,
                orientation,
                viewport,
                elements,
            },
        );
        ObservePrivacyOutcome::Clean
    }

    pub(crate) fn purge_device(&mut self, device_id: &str) {
        let key = normalize_device_key(device_id);
        self.entries.remove(&key);
    }

    pub(crate) fn clear(&mut self) {
        self.order.clear();
        self.meta.clear();
        self.entries.clear();
    }

    pub(crate) fn viewport(&self, device_id: &str) -> Option<(f64, f64)> {
        self.entries
            .get(&normalize_device_key(device_id))
            .and_then(|entry| entry.viewport)
    }

    pub(crate) fn lookup_element(
        &self,
        device_id: &str,
        ref_id: &str,
        requested_snapshot: Option<&str>,
    ) -> Option<(BoundingBox, (f64, f64))> {
        let entry = self.entries.get(&normalize_device_key(device_id))?;
        if let Some(req_snap) = requested_snapshot
            && entry.snapshot_id.as_deref() != Some(req_snap)
        {
            return None;
        }
        let viewport = entry.viewport?;
        let bounds = *entry.elements.get(ref_id.trim())?;
        Some((bounds, viewport))
    }
}

fn normalize_point(x: f64, y: f64, vw: f64, vh: f64) -> Option<AgentCursorPoint> {
    if ![x, y, vw, vh].iter().all(|v| v.is_finite()) || vw <= 0.0 || vh <= 0.0 {
        return None;
    }
    let fx = (x / vw).clamp(0.0, 1.0);
    let fy = (y / vh).clamp(0.0, 1.0);
    Some(AgentCursorPoint { fx, fy })
}

fn parse_ref_and_snapshot_for_cursor(args: &Value) -> Option<(String, Option<String>)> {
    let nested = args.get("elementRef").or_else(|| args.get("element_ref"));
    let ref_id = [
        args.get("ref"),
        args.get("refId"),
        args.get("ref_id"),
        nested.and_then(|n| n.get("ref")),
        nested.and_then(|n| n.get("refId")),
        nested.and_then(|n| n.get("ref_id")),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())?
    .to_owned();
    let snapshot_id = [
        args.get("snapshotId"),
        args.get("snapshot_id"),
        nested.and_then(|n| n.get("snapshotId")),
        nested.and_then(|n| n.get("snapshot_id")),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_owned);
    Some((ref_id, snapshot_id))
}

/// Emits coordinate / bounding-box / swipe-trail updates for an already-tracked phone call.
/// Callers must call `phases.track_with_action` BEFORE invoking this helper.
pub(crate) fn emit_phone_action_cursor(
    phases: &ScreenCursorPhases,
    cache: &PhoneCursorCache,
    target_ref: &ScreenTargetRef,
    device_id: &str,
    method: PhoneMethod,
    args: &Value,
) {
    match method {
        PhoneMethod::PhoneTap => {
            if let (Some(x), Some(y)) = (
                args.get("x").and_then(Value::as_f64),
                args.get("y").and_then(Value::as_f64),
            ) {
                if let Some((vw, vh)) = cache.viewport(device_id)
                    && let Some(point) = normalize_point(x, y, vw, vh)
                {
                    phases.pointed_with_meta(
                        target_ref,
                        point,
                        true,
                        CursorPointMeta {
                            action: Some(AgentCursorAction::Clicking),
                            target_bounds: None,
                            swipe_trail: None,
                        },
                    );
                }
                return;
            }
            if let Some((ref_id, snap_id)) = parse_ref_and_snapshot_for_cursor(args)
                && let Some((bounds, (vw, vh))) =
                    cache.lookup_element(device_id, &ref_id, snap_id.as_deref())
            {
                let (cx, cy) = bounds.center();
                if let Some(point) = normalize_point(cx, cy, vw, vh) {
                    let target_bounds = AgentCursorBounds::from_viewport_rect(
                        bounds.x,
                        bounds.y,
                        bounds.width,
                        bounds.height,
                        vw,
                        vh,
                    );
                    phases.pointed_with_meta(
                        target_ref,
                        point,
                        true,
                        CursorPointMeta {
                            action: Some(AgentCursorAction::Clicking),
                            target_bounds,
                            swipe_trail: None,
                        },
                    );
                }
            }
        }
        PhoneMethod::PhoneType => {
            if let Some((ref_id, snap_id)) = parse_ref_and_snapshot_for_cursor(args)
                && let Some((bounds, (vw, vh))) =
                    cache.lookup_element(device_id, &ref_id, snap_id.as_deref())
            {
                let (cx, cy) = bounds.center();
                if let Some(point) = normalize_point(cx, cy, vw, vh) {
                    let target_bounds = AgentCursorBounds::from_viewport_rect(
                        bounds.x,
                        bounds.y,
                        bounds.width,
                        bounds.height,
                        vw,
                        vh,
                    );
                    phases.pointed_with_meta(
                        target_ref,
                        point,
                        true,
                        CursorPointMeta {
                            action: Some(AgentCursorAction::Typing),
                            target_bounds,
                            swipe_trail: None,
                        },
                    );
                }
            }
        }
        PhoneMethod::PhoneSwipe => {
            if let (Some(sx), Some(sy), Some(ex), Some(ey)) = (
                args.get("startX").and_then(Value::as_f64),
                args.get("startY").and_then(Value::as_f64),
                args.get("endX").and_then(Value::as_f64),
                args.get("endY").and_then(Value::as_f64),
            ) && let Some((vw, vh)) = cache.viewport(device_id)
                && let (Some(from), Some(to)) = (
                    normalize_point(sx, sy, vw, vh),
                    normalize_point(ex, ey, vw, vh),
                )
            {
                let trail = AgentCursorTrail { from, to };
                phases.pointed_with_meta(
                    target_ref,
                    from,
                    false,
                    CursorPointMeta {
                        action: Some(AgentCursorAction::Swiping),
                        target_bounds: None,
                        swipe_trail: Some(trail),
                    },
                );
                phases.pointed_with_meta(
                    target_ref,
                    to,
                    true,
                    CursorPointMeta {
                        action: Some(AgentCursorAction::Swiping),
                        target_bounds: None,
                        swipe_trail: Some(trail),
                    },
                );
            }
        }
        _ => {}
    }
}

fn batch_step_wire_to_phone_method(method_wire: &str) -> Option<PhoneMethod> {
    match method_wire {
        "tap" => Some(PhoneMethod::PhoneTap),
        "type" => Some(PhoneMethod::PhoneType),
        "swipe" => Some(PhoneMethod::PhoneSwipe),
        "press" => Some(PhoneMethod::PhonePress),
        "press_key" => Some(PhoneMethod::PhonePressKey),
        "open_app" => Some(PhoneMethod::PhoneOpenApp),
        "wait_for" => Some(PhoneMethod::PhoneWaitFor),
        "wait_gone" => Some(PhoneMethod::PhoneWaitGone),
        "wait_stable" => Some(PhoneMethod::PhoneWaitStable),
        "observe" => Some(PhoneMethod::PhoneObserve),
        _ => None,
    }
}

struct LiveBatchCursorObserver {
    phases: ScreenCursorPhases,
    bindings: Arc<Mutex<crate::screen::child::Bindings>>,
    target_ref: ScreenTargetRef,
    device_id: String,
    cell_id: String,
    call_id: u64,
    privacy_hidden: AtomicBool,
}

impl PhoneBatchCursorObserver for LiveBatchCursorObserver {
    fn on_step_start(
        &self,
        step_index: usize,
        method_wire: &str,
        args: &Value,
    ) -> Option<HostCallGuard> {
        let method = batch_step_wire_to_phone_method(method_wire)?;
        if self.privacy_hidden.load(Ordering::Acquire) && method != PhoneMethod::PhoneObserve {
            return None;
        }
        let action = phone_call_action(method);
        {
            let mut table = self
                .bindings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            table.record_cursor_target(self.target_ref.clone());
        }
        let step_key = CallKey::Text(format!("{}\0{}\0{step_index}", self.cell_id, self.call_id));
        let guard = self
            .phases
            .track_with_action(&self.target_ref, step_key, action);
        let table = self
            .bindings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        emit_phone_action_cursor(
            &self.phases,
            &table.phone_cursor_cache,
            &self.target_ref,
            &self.device_id,
            method,
            args,
        );
        Some(guard)
    }

    fn on_observe_reply(&self, reply_value: &Value, image: Option<&AppImage>) {
        let outcome = {
            let mut table = self
                .bindings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            table
                .phone_cursor_cache
                .ingest_observe(&self.device_id, reply_value, image)
        };
        match outcome {
            ObservePrivacyOutcome::Clean => {
                self.privacy_hidden.store(false, Ordering::Release);
            }
            ObservePrivacyOutcome::Unclean => {
                self.privacy_hidden.store(true, Ordering::Release);
                self.phases
                    .paused(&self.target_ref, CursorHideReason::Private);
            }
            ObservePrivacyOutcome::Hide(reason) => {
                self.privacy_hidden.store(true, Ordering::Release);
                self.phases.paused(&self.target_ref, reason);
            }
        }
    }
}

/// Builds a [`PhoneCursorBatchHook`] bound to the cell's live cursor phases and thread bindings.
pub(in crate::screen) fn make_batch_cursor_hook(
    phases: ScreenCursorPhases,
    bindings: Arc<Mutex<crate::screen::child::Bindings>>,
    target_ref: ScreenTargetRef,
    device_id: String,
    cell_id: String,
    call_id: u64,
) -> PhoneCursorBatchHook {
    PhoneCursorBatchHook::new(Arc::new(LiveBatchCursorObserver {
        phases,
        bindings,
        target_ref,
        device_id,
        cell_id,
        call_id,
        privacy_hidden: AtomicBool::new(false),
    }))
}

#[cfg(test)]
#[path = "phone_cursor_tests.rs"]
mod tests;
