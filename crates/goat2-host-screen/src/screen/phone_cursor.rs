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
        | PhoneMethod::PhoneWaitStable
        | PhoneMethod::PhoneAssert => Some(AgentCursorAction::Looking),
        PhoneMethod::PhoneTap => Some(AgentCursorAction::Clicking),
        PhoneMethod::PhoneType | PhoneMethod::PhonePress | PhoneMethod::PhonePressKey => {
            Some(AgentCursorAction::Typing)
        }
        PhoneMethod::PhoneSwipe
        | PhoneMethod::PhoneScrollUntilVisible
        | PhoneMethod::PhonePinch
        | PhoneMethod::PhoneRotate => Some(AgentCursorAction::Swiping),
        PhoneMethod::PhoneOpenApp | PhoneMethod::PhoneOpenUrl => {
            Some(AgentCursorAction::Navigating)
        }
        PhoneMethod::PhoneBind
        | PhoneMethod::PhoneDescribe
        | PhoneMethod::PhoneClaimControl
        | PhoneMethod::PhoneReleaseControl
        | PhoneMethod::PhoneReleaseHid
        | PhoneMethod::PhoneEmergencyStop
        | PhoneMethod::PhoneFillSecret
        | PhoneMethod::PhoneFillLogin
        | PhoneMethod::PhoneWaitAuth
        | PhoneMethod::PhoneBatch
        | PhoneMethod::PhoneListApps
        | PhoneMethod::PhoneSyslog
        | PhoneMethod::PhoneRecord
        | PhoneMethod::PhoneDnd
        | PhoneMethod::PhoneVoiceover
        | PhoneMethod::PhoneFiles
        | PhoneMethod::PhoneClipboard => None,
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
            | PhoneMethod::PhoneClipboard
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
        "device_locked" | "device_lock_state_unknown" => {
            Some((CursorHideReason::ScreenLocked, true))
        }
        "human_input_active"
        | "control_paused"
        | "device_paused"
        | "emergency_stopped"
        | "computer_use_emergency_stopped"
        | "phone_emergency_stopped"
        | "control_locked"
        | "stale_control_epoch"
        | "operator_only" => Some((CursorHideReason::Takeover, false)),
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

#[path = "phone_cursor_cache.rs"]
mod cache;
pub(crate) use cache::PhoneCursorCache;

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
        "assert" => Some(PhoneMethod::PhoneAssert),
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
