//! Atomic `tap_point` and bounded `scroll_until_visible` fallback on [`Goat2PhoneAdapter`].

use serde_json::{Value, json};

use super::*;
use crate::protocol::{ScrollDirection, ScrollUntilVisibleOptions};

impl Goat2PhoneAdapter {
    /// Attempts an atomic `tap_point` RPC when backed by a sidecar that explicitly advertises
    /// `capabilities.tapPoint: true`. Returns `None` when the caller should fall back to paced
    /// `TouchBegin` + dwell + `TouchEnd` live input.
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

    /// Same as [`Self::try_atomic_tap_point`], called immediately after `coverRecheck` cleared a
    /// `target_covered` (`NotSent`) refusal from `act(Tap)`: reuses the foreground/surface
    /// verification just performed milliseconds earlier without repeating `probe_foreground` or
    /// `observe_background`, while still enforcing taint, curtain, control epoch, policy, cached
    /// secure-box screening, and on-dispatch `expectedForegroundBundle`.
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
                // Require fresh AX secure-box screening for raw coordinate taps whenever the sidecar
                // does not advertise on-device atomic secure screening.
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

    /// Bounded multi-step fallback for `scroll_until_visible` when the attached sidecar does not
    /// implement the native `scroll_until_visible` RPC.
    ///
    /// Once any swipe has been delivered (`swipes_performed > 0`), subsequent errors or refusals
    /// never downgrade to `ActionEffect::NotSent` (so callers and the idempotency ledger never
    /// replay already-delivered swipes), and each swipe derives a fresh step-scoped `command_id`.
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
            Err(PhoneError::Unimplemented(_)) => {}
            Err(err) => {
                self.mark_mutated_since_observe(&target.device_id);
                if matches!(err, PhoneError::Transport(_)) {
                    self.mark_adapter_tainted(&target.device_id);
                }
                return sidecar_error_receipt("phone.scrollUntilVisible", &err, true);
            }
        }

        // Graceful fallback: bounded observe -> match -> swipe loop. Every observation renumbers
        // the elements, so an @eN ref alone would name whatever holds that number next.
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
        let mut swipes_performed = 0u32;
        for step in 0..=options.max_swipes {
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
            if let Some(matched_ref) = find_matching_element_ref(&obs.detail, options, viewport) {
                return CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: obs.snapshot_id,
                    error_code: None,
                    nothing_sent: false,
                    detail: json!({
                        "method": "phone.scrollUntilVisible",
                        "found": true,
                        "matchedRef": matched_ref,
                        "swipesPerformed": swipes_performed,
                        "direction": options.direction,
                    }),
                };
            }
            if step == options.max_swipes {
                break;
            }
            let (vw, vh) = viewport.unwrap_or((390.0, 844.0));
            let (sx, sy, ex, ey) =
                scroll_swipe_coords(vw, vh, options.direction, options.step_ratio);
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

/// A search that ended without the target, with every swipe confirmed, is an answer and no failure:
/// the caller reads `found: false` and why. The receipt names no snapshot, so refs the caller still
/// holds keep the snapshot they came from, and it carries no free text of the sidecar.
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

/// Why the sidecar's own scroll ended without the target, or `None` when its receipt is anything
/// else: a match, an unknown effect, or a guard, lock or curtain stop.
fn native_miss_reason(receipt: &CommandReceipt) -> Option<&'static str> {
    if receipt.effect == ActionEffect::Unknown || receipt.verdict == CommandVerdict::Unverifiable {
        return None;
    }
    match receipt.error_code.as_deref() {
        Some("scroll_not_found") => Some("scroll_not_found"),
        Some("scroll_max_swipes_reached") => Some("scroll_max_swipes_reached"),
        Some("scroll_at_edge") => Some("scroll_at_edge"),
        // Unsent, this is the usual refusal: no swipe ran.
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

/// The refusal code of a screen the scroll must not go on with, read from a fresh observation.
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

/// Whether at least `min_ratio` of the element shows in the viewport. An element larger than the
/// viewport is measured against the viewport. One without usable bounds is never visible.
fn is_visible(element: &Value, vw: f64, vh: f64, min_ratio: f64) -> bool {
    let side = |key: &str| {
        element
            .get("bounds")
            .and_then(|bounds| bounds.get(key))
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
    };
    let (Some(x), Some(y), Some(width), Some(height)) =
        (side("x"), side("y"), side("width"), side("height"))
    else {
        return false;
    };
    let shown_width = (x + width).min(vw) - x.max(0.0);
    let shown_height = (y + height).min(vh) - y.max(0.0);
    if width <= 0.0 || height <= 0.0 || shown_width <= 0.0 || shown_height <= 0.0 {
        return false;
    }
    shown_width * shown_height / (width * height).min(vw * vh) >= min_ratio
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

fn find_matching_element_ref(
    detail: &Value,
    options: &ScrollUntilVisibleOptions,
    viewport: Option<(f64, f64)>,
) -> Option<String> {
    let elements = detail.get("elements")?.as_array()?;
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
        // Without the screen's size nothing says what is in view, so the match stands.
        if viewport.is_some_and(|(vw, vh)| !is_visible(el, vw, vh, options.min_visible_ratio)) {
            continue;
        }
        return Some(ref_id.to_owned());
    }
    None
}

/// The screen's size in points, from any place an observation reports it.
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
