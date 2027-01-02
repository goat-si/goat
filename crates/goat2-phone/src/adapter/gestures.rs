//! Atomic `tap_point` and bounded `scroll_until_visible` fallback on [`Goat2PhoneAdapter`].

use serde_json::{Value, json};

use super::*;
use crate::protocol::{
    BoundingBox, KEYBOARD_OCCLUDES_TARGET_CODE, ScrollDirection, ScrollUntilVisibleOptions,
};

/// Default pinch span in points/pixels when the caller does not specify `spanPt`.
pub(crate) fn default_pinch_span(viewport: Option<(f64, f64)>) -> f64 {
    viewport
        .map(|(w, h)| (w.min(h) * 0.25).clamp(40.0, 240.0))
        .unwrap_or(160.0)
}

/// Default rotation radius in points/pixels when the caller does not specify `radiusPt`.
pub(crate) fn default_rotate_radius(viewport: Option<(f64, f64)>) -> f64 {
    viewport
        .map(|(w, h)| (w.min(h) * 0.15).clamp(24.0, 140.0))
        .unwrap_or(80.0)
}

/// One finger path segment `(start, end)` in screen coordinates.
pub(crate) type FingerSegment = ((f64, f64), (f64, f64));

/// Returns the two straight finger segments `(start, end)` of a pinch gesture,
/// or `None` if derived coordinates overflow finite `f64` bounds.
pub(crate) fn pinch_finger_segments(
    center_x: f64,
    center_y: f64,
    scale: f64,
    span_pt: Option<f64>,
    viewport: Option<(f64, f64)>,
) -> Option<[FingerSegment; 2]> {
    let r0 = span_pt.unwrap_or_else(|| default_pinch_span(viewport)) * 0.5;
    let r1 = r0 * scale;
    let segments = [
        ((center_x - r0, center_y), (center_x - r1, center_y)),
        ((center_x + r0, center_y), (center_x + r1, center_y)),
    ];
    segments
        .iter()
        .all(|((x1, y1), (x2, y2))| {
            x1.is_finite() && y1.is_finite() && x2.is_finite() && y2.is_finite()
        })
        .then_some(segments)
}

/// Returns sampled polyline segments covering both circular finger arcs of a rotation gesture,
/// or `None` if derived coordinates overflow finite `f64` bounds.
pub(crate) fn rotate_finger_segments(
    center_x: f64,
    center_y: f64,
    angle_radians: f64,
    radius_pt: Option<f64>,
    viewport: Option<(f64, f64)>,
) -> Option<Vec<FingerSegment>> {
    let r = radius_pt.unwrap_or_else(|| default_rotate_radius(viewport));
    if !r.is_finite() {
        return None;
    }
    let steps =
        ((angle_radians.abs() / (std::f64::consts::PI / 16.0)).ceil() as usize).clamp(8, 64);
    let mut segments = Vec::with_capacity(steps * 2);
    for base in [0.0_f64, std::f64::consts::PI] {
        let mut prev = (center_x + r * base.cos(), center_y + r * base.sin());
        if !prev.0.is_finite() || !prev.1.is_finite() {
            return None;
        }
        for i in 1..=steps {
            let theta = base + angle_radians * (i as f64 / steps as f64);
            let next = (center_x + r * theta.cos(), center_y + r * theta.sin());
            if !next.0.is_finite() || !next.1.is_finite() {
                return None;
            }
            segments.push((prev, next));
            prev = next;
        }
    }
    Some(segments)
}

impl Goat2PhoneAdapter {
    /// Require `capabilities.tapPoint: true`. On `None`, use TouchBegin, dwell and TouchEnd.
    pub async fn try_atomic_tap_point(
        &self,
        target: impl Into<CommandTarget>,
        x: f64,
        y: f64,
        hold_ms: Option<u64>,
    ) -> Option<CommandReceipt> {
        self.try_atomic_tap_point_inner(target.into(), x, y, hold_ms, false)
            .await
    }

    /// Reuse foreground and surface checks only after clearing an unsent `target_covered` refusal.
    /// Still check taint, curtain, epoch, policy, cached secure boxes and dispatch binding to
    /// `expectedForegroundBundle`.
    pub async fn try_atomic_tap_point_after_cover_recheck(
        &self,
        target: impl Into<CommandTarget>,
        x: f64,
        y: f64,
    ) -> Option<CommandReceipt> {
        self.try_atomic_tap_point_inner(target.into(), x, y, None, true)
            .await
    }

    async fn try_atomic_tap_point_inner(
        &self,
        target: CommandTarget,
        x: f64,
        y: f64,
        hold_ms: Option<u64>,
        after_cover_recheck: bool,
    ) -> Option<CommandReceipt> {
        let target = target.fenced(&self.privacy_curtain);
        if !self.use_sidecar_for(&target.device_id).await {
            return None;
        }
        let (caps, expected_peer) = self.sidecar_capabilities_with_peer().await;
        if !caps.tap_point {
            return None;
        }
        if !x.is_finite() || !y.is_finite() {
            return Some(CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("invalid_argument".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.tapPoint",
                    "reason": "tap coordinates must be finite",
                }),
            });
        }
        let dev_lock = self.device_recovery_lock(&target.device_id);
        let _recovery_guard = dev_lock.lock().await;
        if self.is_adapter_tainted(&target.device_id) {
            return Some(CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("tainted_session".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.tapPoint",
                    "reason": "session is tainted; observe and clear_taint before tapping",
                }),
            });
        }
        if let Some(refusal) = self.sidecar_wait_auth_refusal(&target.device_id, "phone.tapPoint") {
            return Some(refusal);
        }
        if self.privacy_curtain.is_active(&target.device_id) {
            return Some(CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("privacy_curtain_active".to_owned()),
                nothing_sent: true,
                detail: json!({ "method": "phone.tapPoint" }),
            });
        }
        if target.control_epoch.is_none() {
            return Some(CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("control_locked".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.tapPoint",
                    "reason": "explicit controlEpoch is required for tap_point",
                }),
            });
        }
        let preverified_cover_fg = if after_cover_recheck && caps.foreground_binding {
            let cached = self
                .last_observed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&target.device_id)
                .cloned();
            if let Some(obs) = cached
                && !obs.mutated_since_observe
                && obs.locked == Some(false)
                && !obs.secure_screen_detected
                && obs.secure_boxes_complete
                && obs
                    .foreground_verified_at
                    .or(obs.observed_at)
                    .is_some_and(|at| at.elapsed() <= foreground::FRESH_OBSERVATION_FAST_PATH_TTL)
                && let Some(fg) = obs.foreground_bundle
                && expected_peer.is_some()
            {
                let platform = self.resolve_device_platform(&target.device_id).await;
                if let PolicyDecision::Deny { code, reason } =
                    self.policy_guard.evaluate(&PolicyContext {
                        device_id: target.device_id.clone(),
                        platform,
                        foreground_bundle: Some(fg.clone()),
                        allow_control: true,
                        method: "phone.tapPoint".to_owned(),
                        is_mutating: true,
                        secret_handle: None,
                    })
                {
                    return Some(CommandReceipt {
                        verdict: CommandVerdict::Refused,
                        effect: ActionEffect::NotSent,
                        snapshot_id: None,
                        error_code: Some(code),
                        nothing_sent: true,
                        detail: json!({ "method": "phone.tapPoint", "reason": reason }),
                    });
                }
                Some(VerifiedSidecarForeground {
                    bundle: Some(fg),
                    expected_peer,
                })
            } else {
                None
            }
        } else {
            None
        };
        let verified_fg = match preverified_cover_fg {
            Some(fg) => fg,
            None => {
                // Without atomic device screening, raw taps need fresh AX secure boxes.
                let require_fresh_secure_boxes = !caps.atomic_swipe_secure_screening;
                match self
                    .verify_sidecar_mutation_foreground(
                        &target,
                        "phone.tapPoint",
                        None,
                        require_fresh_secure_boxes,
                    )
                    .await
                {
                    Ok(fg) => fg,
                    Err(refusal) => return Some(refusal),
                }
            }
        };
        if let Some(refusal) =
            self.check_cached_swipe_security_coords(&target.device_id, x, y, x, y)
        {
            return Some(refusal);
        }
        if !crate::input_budget::has_input_budget() {
            return Some(crate::input_budget::deadline_exceeded_receipt(
                "phone.tapPoint",
            ));
        }
        match self
            .sidecar
            .tap_point_bound(
                &target,
                x,
                y,
                hold_ms,
                verified_fg.bundle.as_deref(),
                verified_fg.expected_peer,
            )
            .await
        {
            Ok(mut receipt) => {
                crate::refusal::normalize_policy_denied_receipt(&mut receipt);
                if receipt.effect != ActionEffect::NotSent {
                    self.mark_mutated_since_observe(&target.device_id);
                }
                if receipt.effect.is_tainting() {
                    self.mark_adapter_tainted(&target.device_id);
                }
                self.note_sidecar_pause_refusal(&target.device_id, &receipt)
                    .await;
                Some(receipt)
            }
            Err(PhoneError::Unimplemented(_)) => None,
            Err(err) => {
                self.mark_mutated_since_observe(&target.device_id);
                if matches!(err, PhoneError::Transport(_)) {
                    self.mark_adapter_tainted(&target.device_id);
                }
                let mut receipt = sidecar_error_receipt("phone.tapPoint", &err, true);
                crate::refusal::normalize_policy_denied_receipt(&mut receipt);
                self.note_sidecar_pause_refusal(&target.device_id, &receipt)
                    .await;
                Some(receipt)
            }
        }
    }

    /// Bound the fallback when native scrolling is unavailable. Give each swipe a fresh command ID
    /// and never return `NotSent` after delivery, or retries could replay swipes.
    pub(super) async fn scroll_until_visible_sidecar(
        &self,
        target: &CommandTarget,
        options: &ScrollUntilVisibleOptions,
        expected_fg: Option<&str>,
        expected_peer: Option<UdsPeerIdentity>,
    ) -> CommandReceipt {
        if let Err(err) = options.validate() {
            return CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("invalid_argument".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.scrollUntilVisible",
                    "reason": err.to_string(),
                }),
            };
        }
        if !crate::input_budget::has_input_budget() {
            return crate::input_budget::deadline_exceeded_receipt("phone.scrollUntilVisible");
        }
        let mut swipes_performed = 0u32;
        let mut initial_swipes = 0u32;
        let mut any_swipe_landed = false;
        let mut last_occluded_bounds: Option<Option<BoundingBox>> = None;
        match self
            .sidecar
            .scroll_until_visible_bound(target, options, expected_fg, expected_peer)
            .await
        {
            Ok(receipt) => {
                if receipt.effect != ActionEffect::NotSent {
                    self.mark_mutated_since_observe(&target.device_id);
                }
                if receipt.effect.is_tainting() {
                    self.mark_adapter_tainted(&target.device_id);
                }
                if let Some((occluded_bounds, visible_ratio)) =
                    native_found_occluded_by_keyboard(&receipt, options)
                {
                    let native_swipes = receipt
                        .detail
                        .get("swipesPerformed")
                        .and_then(Value::as_u64)
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(0);
                    any_swipe_landed = native_swipes > 0
                        || (receipt.effect != ActionEffect::NotSent && !receipt.nothing_sent);
                    let can_continue = options
                        .target_text
                        .as_deref()
                        .is_some_and(|text| !text.trim().is_empty())
                        && native_swipes < options.max_swipes;
                    if !can_continue {
                        return keyboard_occludes_target_receipt(
                            native_swipes,
                            any_swipe_landed,
                            Some(visible_ratio),
                            options.min_visible_ratio,
                        );
                    }
                    swipes_performed = native_swipes;
                    initial_swipes = native_swipes;
                    last_occluded_bounds = Some(occluded_bounds);
                } else {
                    return match native_miss_reason(&receipt) {
                        Some(reason) => scroll_miss(
                            options,
                            reason,
                            receipt
                                .detail
                                .get("swipesPerformed")
                                .and_then(Value::as_u64),
                        ),
                        None => receipt,
                    };
                }
            }
            Err(PhoneError::Unimplemented(_)) => {}
            Err(err) => {
                self.mark_mutated_since_observe(&target.device_id);
                if matches!(err, PhoneError::Transport(_)) {
                    self.mark_adapter_tainted(&target.device_id);
                }
                return sidecar_error_receipt("phone.scrollUntilVisible", &err, true);
            }
        }

        // Each observation renumbers elements, so a bare @eN cannot identify a scroll target.
        if options
            .target_text
            .as_deref()
            .is_none_or(|text| text.trim().is_empty())
        {
            return CommandReceipt {
                verdict: CommandVerdict::Refused,
                effect: ActionEffect::NotSent,
                snapshot_id: None,
                error_code: Some("scroll_ref_unsupported".to_owned()),
                nothing_sent: true,
                detail: json!({
                    "method": "phone.scrollUntilVisible",
                    "reason": "this sidecar cannot follow an @eN ref while scrolling",
                }),
            };
        }
        let mut fallback_options = options.clone();
        fallback_options.target_ref_id = None;
        let mut last_layout_sig: Option<Vec<String>> = None;
        for step in initial_swipes..=options.max_swipes {
            if self.privacy_curtain.is_active(&target.device_id) {
                return aggregate_scroll_failure(
                    "privacy_curtain_active",
                    "privacy curtain active during scrollUntilVisible",
                    swipes_performed,
                );
            }
            let mut obs_target = target.clone();
            obs_target.command_id = None;
            let obs = self.observe(obs_target).await;
            if obs.verdict != CommandVerdict::Confirmed {
                if swipes_performed == 0 {
                    return obs;
                }
                let code = obs.error_code.as_deref().unwrap_or("scroll_observe_failed");
                return aggregate_scroll_failure(
                    code,
                    "observation failed after one or more scroll swipes landed",
                    swipes_performed,
                );
            }
            if let Some(code) = guarded_screen(&obs.detail) {
                return aggregate_scroll_failure(
                    code,
                    "a protected or locked screen appeared during scrollUntilVisible",
                    swipes_performed,
                );
            }
            let viewport = extract_viewport_dims(&obs.detail);
            let keyboard_bounds = crate::cover::extract_keyboard_bounds(&obs.detail, viewport);
            let layout_sig = scroll_layout_signature(&obs.detail);
            match inspect_scroll_match(
                &obs.detail,
                &fallback_options,
                viewport,
                keyboard_bounds.as_ref(),
            ) {
                ScrollMatch::Visible { ref_id } => {
                    return CommandReceipt {
                        verdict: CommandVerdict::Confirmed,
                        effect: ActionEffect::Done,
                        snapshot_id: obs.snapshot_id,
                        error_code: None,
                        nothing_sent: false,
                        detail: json!({
                            "method": "phone.scrollUntilVisible",
                            "found": true,
                            "matchedRef": ref_id,
                            "swipesPerformed": swipes_performed,
                            "direction": options.direction,
                        }),
                    };
                }
                ScrollMatch::KeyboardOccluded {
                    bounds,
                    visible_ratio,
                } => {
                    let progressed = swipes_performed > initial_swipes;
                    let bounds_stuck = last_occluded_bounds
                        .flatten()
                        .zip(bounds)
                        .is_some_and(|(prev, curr)| bounds_close(&prev, &curr));
                    let layout_stuck = last_layout_sig
                        .as_ref()
                        .is_some_and(|prev| prev == &layout_sig);
                    if (progressed && (bounds_stuck || layout_stuck)) || step == options.max_swipes
                    {
                        return keyboard_occludes_target_receipt(
                            swipes_performed,
                            any_swipe_landed || swipes_performed > 0,
                            Some(visible_ratio),
                            options.min_visible_ratio,
                        );
                    }
                    last_occluded_bounds = Some(bounds);
                    last_layout_sig = Some(layout_sig);
                }
                ScrollMatch::NotVisible => {
                    last_occluded_bounds = None;
                    last_layout_sig = Some(layout_sig);
                    if step == options.max_swipes {
                        break;
                    }
                }
            }
            let (vw, vh) = viewport.unwrap_or((390.0, 844.0));
            let usable_vh = keyboard_bounds
                .filter(|kb| kb.y >= vh * 0.25 && kb.y < vh)
                .map_or(vh, |kb| kb.y);
            let (sx, sy, ex, ey) =
                scroll_swipe_coords(vw, usable_vh, options.direction, options.step_ratio);
            if let Some(mut refusal) =
                self.check_cached_swipe_security_coords(&target.device_id, sx, sy, ex, ey)
            {
                if swipes_performed > 0 {
                    refusal.effect = ActionEffect::Unknown;
                    refusal.nothing_sent = false;
                    if let Some(obj) = refusal.detail.as_object_mut() {
                        obj.insert("swipesPerformed".to_owned(), json!(swipes_performed));
                    }
                }
                return refusal;
            }
            let swipe_cmd = PhoneCommand::Swipe {
                start_x: sx.round() as i32,
                start_y: sy.round() as i32,
                end_x: ex.round() as i32,
                end_y: ey.round() as i32,
                duration_ms: 300,
                motion: options.movement.swipe_motion(),
                edge: DigitizerEdge::None,
            };
            let mut step_target = target.clone();
            step_target.command_id = target
                .command_id
                .as_deref()
                .map(|id| format!("{id}:step{}", step + 1));
            if !crate::input_budget::has_input_budget() {
                return if swipes_performed == 0 {
                    crate::input_budget::deadline_exceeded_receipt("phone.scrollUntilVisible")
                } else {
                    scroll_miss(
                        options,
                        "deadline_exceeded",
                        Some(u64::from(swipes_performed)),
                    )
                };
            }
            let swiped = self
                .sidecar
                .act_with_foreground_bound(&step_target, &swipe_cmd, expected_fg, expected_peer)
                .await;
            if !matches!(&swiped, Ok(r) if r.effect == ActionEffect::NotSent) {
                self.mark_mutated_since_observe(&target.device_id);
            }
            match swiped {
                Ok(r)
                    if r.verdict == CommandVerdict::Confirmed && r.effect == ActionEffect::Done =>
                {
                    swipes_performed += 1;
                    any_swipe_landed = true;
                }
                Ok(mut r) => {
                    if r.effect.is_tainting() {
                        self.mark_adapter_tainted(&target.device_id);
                    }
                    if swipes_performed > 0 && r.effect == ActionEffect::NotSent {
                        r.effect = ActionEffect::Unknown;
                        r.nothing_sent = false;
                        if let Some(obj) = r.detail.as_object_mut() {
                            obj.insert("swipesPerformed".to_owned(), json!(swipes_performed));
                        }
                    }
                    return r;
                }
                Err(err) => {
                    if matches!(err, PhoneError::Transport(_)) {
                        self.mark_adapter_tainted(&target.device_id);
                    }
                    let mut receipt = sidecar_error_receipt("phone.scrollUntilVisible", &err, true);
                    if swipes_performed > 0 && receipt.effect == ActionEffect::NotSent {
                        receipt.effect = ActionEffect::Unknown;
                        receipt.nothing_sent = false;
                        if let Some(obj) = receipt.detail.as_object_mut() {
                            obj.insert("swipesPerformed".to_owned(), json!(swipes_performed));
                        }
                    }
                    return receipt;
                }
            }
        }
        scroll_miss(
            options,
            "scroll_max_swipes_reached",
            Some(u64::from(swipes_performed)),
        )
    }
}

/// A confirmed search miss reports `found: false` and a reason without driver text or a new
/// snapshot that would rebind refs.
fn scroll_miss(
    options: &ScrollUntilVisibleOptions,
    reason: &'static str,
    swipes_performed: Option<u64>,
) -> CommandReceipt {
    let mut detail = json!({
        "method": "phone.scrollUntilVisible",
        "found": false,
        "reason": reason,
        "maxSwipes": options.max_swipes,
        "direction": options.direction,
    });
    if let Some(swipes) = swipes_performed {
        detail["swipesPerformed"] = json!(swipes);
    }
    CommandReceipt {
        verdict: CommandVerdict::Confirmed,
        effect: ActionEffect::Done,
        snapshot_id: None,
        error_code: None,
        nothing_sent: false,
        detail,
    }
}

/// Explain only completed misses, excluding matches, uncertainty and safety stops.
fn native_miss_reason(receipt: &CommandReceipt) -> Option<&'static str> {
    if receipt.effect == ActionEffect::Unknown || receipt.verdict == CommandVerdict::Unverifiable {
        return None;
    }
    match receipt.error_code.as_deref() {
        Some("scroll_not_found") => Some("scroll_not_found"),
        Some("scroll_max_swipes_reached") => Some("scroll_max_swipes_reached"),
        Some("scroll_at_edge") => Some("scroll_at_edge"),
        Some("deadline_exceeded") if receipt.effect == ActionEffect::Done => {
            Some("deadline_exceeded")
        }
        None if receipt.verdict == CommandVerdict::Confirmed
            && receipt.detail.get("found").and_then(Value::as_bool) == Some(false) =>
        {
            Some("scroll_not_found")
        }
        _ => None,
    }
}

fn guarded_screen(detail: &Value) -> Option<&'static str> {
    let on = |key: &str| detail.get(key).and_then(Value::as_bool) == Some(true);
    if on("privacyCurtainActive") {
        Some("privacy_curtain_active")
    } else if on("secureScreenDetected") {
        Some("secure_screen_detected")
    } else if on("locked") {
        Some("device_locked")
    } else {
        None
    }
}

/// Outcome of inspecting one observation frame against `scroll_until_visible` criteria.
#[derive(Debug, Clone, PartialEq)]
enum ScrollMatch {
    Visible {
        ref_id: String,
    },
    KeyboardOccluded {
        bounds: Option<BoundingBox>,
        visible_ratio: f64,
    },
    NotVisible,
}

fn parse_element_bounds(element: &Value) -> Option<BoundingBox> {
    let bounds = element.get("bounds")?;
    parse_box(bounds)
}

fn parse_box(bounds: &Value) -> Option<BoundingBox> {
    let side = |key: &str| {
        bounds
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
    };
    let b = BoundingBox {
        x: side("x")?,
        y: side("y")?,
        width: side("width")?,
        height: side("height")?,
    };
    (b.width > 0.0 && b.height > 0.0).then_some(b)
}

fn rect_overlap_area(a: &BoundingBox, b: &BoundingBox) -> f64 {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    if x1 > x0 && y1 > y0 {
        (x1 - x0) * (y1 - y0)
    } else {
        0.0
    }
}

fn bounds_close(a: &BoundingBox, b: &BoundingBox) -> bool {
    const STALL_EPS: f64 = 1.0;
    (a.x - b.x).abs() <= STALL_EPS
        && (a.y - b.y).abs() <= STALL_EPS
        && (a.width - b.width).abs() <= STALL_EPS
        && (a.height - b.height).abs() <= STALL_EPS
}

/// Computes `(unobscured_visible_ratio, intersects_keyboard)` for `el_box` against viewport
/// `(vw, vh)` minus an optional on-screen keyboard rectangle.
fn element_visibility_against_keyboard(
    el_box: &BoundingBox,
    viewport: Option<(f64, f64)>,
    keyboard: Option<&BoundingBox>,
) -> (f64, bool) {
    let Some((vw, vh)) = viewport else {
        let el_area = el_box.width * el_box.height;
        if el_area <= 0.0 {
            return (0.0, false);
        }
        let kb_overlap = keyboard.map_or(0.0, |kb| rect_overlap_area(el_box, kb));
        let unobscured = (el_area - kb_overlap).max(0.0);
        return (unobscured / el_area, kb_overlap > 0.0);
    };
    let vx0 = el_box.x.max(0.0);
    let vy0 = el_box.y.max(0.0);
    let vx1 = (el_box.x + el_box.width).min(vw);
    let vy1 = (el_box.y + el_box.height).min(vh);
    if vx1 <= vx0 || vy1 <= vy0 {
        return (0.0, false);
    }
    let shown_rect = BoundingBox {
        x: vx0,
        y: vy0,
        width: vx1 - vx0,
        height: vy1 - vy0,
    };
    let shown_area = shown_rect.width * shown_rect.height;
    let kb_overlap = keyboard.map_or(0.0, |kb| rect_overlap_area(&shown_rect, kb));
    let unobscured_area = (shown_area - kb_overlap).max(0.0);
    let denom = (el_box.width * el_box.height).min(vw * vh);
    if denom <= 0.0 {
        return (0.0, false);
    }
    (unobscured_area / denom, kb_overlap > 0.0)
}

/// Detects when a native sidecar `scroll_until_visible` receipt claims `Confirmed / Found` for a
/// target whose unobscured `visible_ratio < min_visible_ratio` due to keyboard occlusion.
fn native_found_occluded_by_keyboard(
    receipt: &CommandReceipt,
    options: &ScrollUntilVisibleOptions,
) -> Option<(Option<BoundingBox>, f64)> {
    if receipt.verdict != CommandVerdict::Confirmed
        || receipt.detail.get("found").and_then(Value::as_bool) == Some(false)
    {
        return None;
    }
    let detail = &receipt.detail;
    let viewport = extract_viewport_dims(detail);
    let kb_bounds = crate::cover::extract_keyboard_bounds(detail, viewport);
    let matched_bounds = ["matchedBounds", "matched_bounds", "targetBounds", "bounds"]
        .iter()
        .find_map(|key| detail.get(*key).and_then(parse_box))
        .or_else(|| {
            let matched_ref = detail
                .get("matchedRef")
                .or_else(|| detail.get("matched_ref"))
                .and_then(Value::as_str)?;
            detail
                .get("elements")
                .and_then(Value::as_array)?
                .iter()
                .find(|el| {
                    el.get("elementRef")
                        .and_then(|r| r.get("refId"))
                        .or_else(|| el.get("refId"))
                        .or_else(|| el.get("ref"))
                        .and_then(Value::as_str)
                        == Some(matched_ref)
                })
                .and_then(parse_element_bounds)
        });
    let reported_ratio = detail
        .get("visibleRatio")
        .or_else(|| detail.get("visible_ratio"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite());
    let explicit_kb_occluded = detail
        .get("keyboardOccluded")
        .or_else(|| detail.get("keyboard_occluded"))
        .and_then(Value::as_bool)
        == Some(true);

    let (computed_ratio, geom_intersects_kb) = match (matched_bounds.as_ref(), kb_bounds.as_ref()) {
        (Some(el_box), Some(kb)) => {
            let (ratio, hits_kb) = element_visibility_against_keyboard(el_box, viewport, Some(kb));
            (Some(ratio), hits_kb)
        }
        _ => (None, false),
    };
    let intersects_kb = geom_intersects_kb || (explicit_kb_occluded && kb_bounds.is_some());
    let effective_ratio = match (computed_ratio, reported_ratio) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }?;
    (intersects_kb && effective_ratio < options.min_visible_ratio)
        .then_some((matched_bounds, effective_ratio))
}

fn keyboard_occludes_target_receipt(
    swipes_performed: u32,
    swipes_landed: bool,
    visible_ratio: Option<f64>,
    min_visible_ratio: f64,
) -> CommandReceipt {
    let mut detail = json!({
        "method": "phone.scrollUntilVisible",
        "reason": "target remains occluded by the on-screen keyboard after scrolling stalled",
        "swipesPerformed": swipes_performed,
        "minVisibleRatio": min_visible_ratio,
    });
    if let Some(ratio) = visible_ratio {
        detail["visibleRatio"] = json!(ratio);
    }
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: if swipes_landed {
            ActionEffect::Done
        } else {
            ActionEffect::NotSent
        },
        snapshot_id: None,
        error_code: Some(KEYBOARD_OCCLUDES_TARGET_CODE.to_owned()),
        nothing_sent: !swipes_landed,
        detail,
    }
}

fn scroll_layout_signature(detail: &Value) -> Vec<String> {
    let Some(elements) = detail.get("elements").and_then(Value::as_array) else {
        return Vec::new();
    };
    elements
        .iter()
        .filter_map(|el| {
            let role = el.get("role").and_then(Value::as_str).unwrap_or("");
            let label = el.get("label").and_then(Value::as_str).unwrap_or("");
            let b = parse_element_bounds(el)?;
            Some(format!(
                "{role}|{label}|{}|{}|{}|{}",
                b.x.round() as i64,
                b.y.round() as i64,
                b.width.round() as i64,
                b.height.round() as i64
            ))
        })
        .collect()
}

fn aggregate_scroll_failure(code: &str, reason: &str, swipes_performed: u32) -> CommandReceipt {
    let nothing_sent = swipes_performed == 0;
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: if nothing_sent {
            ActionEffect::NotSent
        } else {
            ActionEffect::Unknown
        },
        snapshot_id: None,
        error_code: Some(code.to_owned()),
        nothing_sent,
        detail: json!({
            "method": "phone.scrollUntilVisible",
            "reason": reason,
            "swipesPerformed": swipes_performed,
        }),
    }
}

fn inspect_scroll_match(
    detail: &Value,
    options: &ScrollUntilVisibleOptions,
    viewport: Option<(f64, f64)>,
    keyboard: Option<&BoundingBox>,
) -> ScrollMatch {
    let Some(elements) = detail.get("elements").and_then(Value::as_array) else {
        return ScrollMatch::NotVisible;
    };
    let want_text = options
        .target_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let want_role = options
        .target_role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let want_ref = options
        .target_ref_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut keyboard_occluded: Option<(Option<BoundingBox>, f64)> = None;
    for el in elements {
        let ref_id = el
            .get("elementRef")
            .and_then(|r| r.get("refId"))
            .or_else(|| el.get("refId"))
            .or_else(|| el.get("ref"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(target_ref) = want_ref
            && ref_id != target_ref
        {
            continue;
        }
        if let Some(ref target_role) = want_role {
            let role = el
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !role.contains(target_role) {
                continue;
            }
        }
        if let Some(ref target_text) = want_text {
            let label = el
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let value = el
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !label.contains(target_text) && !value.contains(target_text) {
                continue;
            }
        }
        let el_box = parse_element_bounds(el);
        match (viewport, keyboard, el_box) {
            // Without screen dimensions or keyboard bounds nothing says what is in view.
            (None, None, _) => {
                return ScrollMatch::Visible {
                    ref_id: ref_id.to_owned(),
                };
            }
            (_, _, Some(b)) => {
                let (ratio, intersects_kb) =
                    element_visibility_against_keyboard(&b, viewport, keyboard);
                if ratio >= options.min_visible_ratio {
                    return ScrollMatch::Visible {
                        ref_id: ref_id.to_owned(),
                    };
                }
                if intersects_kb {
                    keyboard_occluded.get_or_insert((Some(b), ratio));
                }
            }
            // Bounds missing while viewport or keyboard is known: cannot confirm visibility.
            (_, _, None) => {}
        }
    }
    match keyboard_occluded {
        Some((bounds, visible_ratio)) => ScrollMatch::KeyboardOccluded {
            bounds,
            visible_ratio,
        },
        None => ScrollMatch::NotVisible,
    }
}

#[cfg(all(test, unix))]
fn find_matching_element_ref(
    detail: &Value,
    options: &ScrollUntilVisibleOptions,
    viewport: Option<(f64, f64)>,
) -> Option<String> {
    let kb = crate::cover::extract_keyboard_bounds(detail, viewport);
    match inspect_scroll_match(detail, options, viewport, kb.as_ref()) {
        ScrollMatch::Visible { ref_id } => Some(ref_id),
        ScrollMatch::KeyboardOccluded { .. } | ScrollMatch::NotVisible => None,
    }
}

pub(crate) fn extract_viewport_dims(detail: &Value) -> Option<(f64, f64)> {
    let size = |from: &Value, width: &str, height: &str| {
        let side = |key: &str| {
            from.get(key)
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite() && *n > 0.0)
        };
        Some((side(width)?, side(height)?))
    };
    size(detail, "viewportWidth", "viewportHeight")
        .or_else(|| size(detail, "viewport_width", "viewport_height"))
        .or_else(|| {
            ["viewport", "screenSize", "screen_size", "geometry"]
                .iter()
                .filter_map(|container| detail.get(*container))
                .find_map(|from| {
                    size(from, "pointWidth", "pointHeight")
                        .or_else(|| size(from, "point_width", "point_height"))
                        .or_else(|| size(from, "width", "height"))
                })
        })
}

fn scroll_swipe_coords(
    vw: f64,
    vh: f64,
    direction: ScrollDirection,
    step_ratio: f64,
) -> (f64, f64, f64, f64) {
    let ratio = step_ratio.clamp(0.15, 0.85);
    let mid_x = vw * 0.5;
    let mid_y = vh * 0.5;
    let half_dy = (vh * 0.65 * ratio) * 0.5;
    let half_dx = (vw * 0.65 * ratio) * 0.5;
    match direction {
        ScrollDirection::Down => (mid_x, mid_y + half_dy, mid_x, mid_y - half_dy),
        ScrollDirection::Up => (mid_x, mid_y - half_dy, mid_x, mid_y + half_dy),
        ScrollDirection::Right => (mid_x + half_dx, mid_y, mid_x - half_dx, mid_y),
        ScrollDirection::Left => (mid_x - half_dx, mid_y, mid_x + half_dx, mid_y),
    }
}

#[cfg(all(test, unix))]
#[path = "gestures_tests.rs"]
mod tests;
