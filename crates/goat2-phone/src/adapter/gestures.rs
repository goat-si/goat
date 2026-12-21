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
        let target = target.into();
        if !self.use_sidecar_for(&target.device_id).await {
            return None;
        }
        let (caps, _) = self.sidecar_capabilities_with_peer().await;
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
        // Require fresh AX secure-box screening for raw coordinate taps whenever the sidecar
        // does not advertise on-device atomic secure screening.
        let require_fresh_secure_boxes = !caps.atomic_swipe_secure_screening;
        let verified_fg = match self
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
                if receipt.effect.is_tainting() {
                    self.mark_adapter_tainted(&target.device_id);
                }
                self.latch_sidecar_pause_receipt(&target.device_id, &receipt);
                Some(receipt)
            }
            Err(PhoneError::Unimplemented(_)) => None,
            Err(err) => {
                if matches!(err, PhoneError::Transport(_)) {
                    self.mark_adapter_tainted(&target.device_id);
                }
                let mut receipt = sidecar_error_receipt("phone.tapPoint", &err, true);
                crate::refusal::normalize_policy_denied_receipt(&mut receipt);
                self.latch_sidecar_pause_receipt(&target.device_id, &receipt);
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
                if receipt.effect.is_tainting() {
                    self.mark_adapter_tainted(&target.device_id);
                }
                return receipt;
            }
            Err(PhoneError::Unimplemented(_)) => {}
            Err(err) => {
                if matches!(err, PhoneError::Transport(_)) {
                    self.mark_adapter_tainted(&target.device_id);
                }
                return sidecar_error_receipt("phone.scrollUntilVisible", &err, true);
            }
        }

        // Graceful fallback: bounded observe -> match -> swipe loop.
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
            if let Some(matched_ref) = find_matching_element_ref(&obs.detail, options) {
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
            let (vw, vh) = extract_viewport_dims(&obs.detail).unwrap_or((390.0, 844.0));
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
                    aggregate_scroll_failure(
                        "deadline_exceeded",
                        "too little cell time left before next scroll swipe",
                        swipes_performed,
                    )
                };
            }
            match self
                .sidecar
                .act_with_foreground_bound(&step_target, &swipe_cmd, expected_fg, expected_peer)
                .await
            {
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
        CommandReceipt {
            verdict: CommandVerdict::Refused,
            effect: if swipes_performed == 0 {
                ActionEffect::NotSent
            } else {
                ActionEffect::Done
            },
            snapshot_id: self.cached_snapshot_id(&target.device_id),
            error_code: Some("scroll_not_found".to_owned()),
            nothing_sent: swipes_performed == 0,
            detail: json!({
                "method": "phone.scrollUntilVisible",
                "found": false,
                "swipesPerformed": swipes_performed,
                "maxSwipes": options.max_swipes,
                "direction": options.direction,
            }),
        }
    }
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
        return Some(ref_id.to_owned());
    }
    None
}

fn extract_viewport_dims(detail: &Value) -> Option<(f64, f64)> {
    let w = detail
        .get("viewportWidth")
        .or_else(|| detail.get("viewport_width"))
        .and_then(Value::as_f64)?;
    let h = detail
        .get("viewportHeight")
        .or_else(|| detail.get("viewport_height"))
        .and_then(Value::as_f64)?;
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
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
