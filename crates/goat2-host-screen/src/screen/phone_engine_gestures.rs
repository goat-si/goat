//! Multi-touch gesture (`pinch`, `rotate`) and bounded `scroll_until_visible` handlers on
//! [`Goat2PhoneEngine`].

use goat2_phone::{
    DEFAULT_SCROLL_MAX_SWIPES, DEFAULT_SCROLL_MIN_VISIBLE_RATIO, DEFAULT_SCROLL_SPINNER_GRACE_MS,
    DEFAULT_SCROLL_STEP_RATIO, MAX_SCROLL_SWIPES, PhoneCommand, ScrollDirection, ScrollMovement,
    ScrollUntilVisibleOptions,
};
use serde_json::Value;

use super::*;

impl Goat2PhoneEngine {
    pub(super) async fn handle_scroll_until_visible(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let target_text = args
            .get("targetText")
            .or_else(|| args.get("target_text"))
            .or_else(|| args.get("text"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let target_role = args
            .get("targetRole")
            .or_else(|| args.get("target_role"))
            .or_else(|| args.get("role"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let target_ref_id = args
            .get("targetRefId")
            .or_else(|| args.get("target_ref_id"))
            .or_else(|| args.get("refId"))
            .or_else(|| args.get("ref"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let direction = match args.get("direction").and_then(Value::as_str).map(str::trim) {
            None | Some("down") => ScrollDirection::Down,
            Some("up") => ScrollDirection::Up,
            Some("left") => ScrollDirection::Left,
            Some("right") => ScrollDirection::Right,
            Some(_) => {
                return Err(invalid_arg(
                    "scrollUntilVisible direction must be 'down', 'up', 'left', or 'right'.",
                ));
            }
        };
        let max_swipes = match args
            .get("maxSwipes")
            .or_else(|| args.get("max_swipes"))
            .and_then(Value::as_u64)
        {
            None => DEFAULT_SCROLL_MAX_SWIPES,
            Some(n) if (1..=u64::from(MAX_SCROLL_SWIPES)).contains(&n) => n as u32,
            Some(_) => {
                return Err(invalid_arg(
                    "scrollUntilVisible maxSwipes must be between 1 and 50.",
                ));
            }
        };
        let step_ratio = args
            .get("stepRatio")
            .or_else(|| args.get("step_ratio"))
            .and_then(Value::as_f64)
            .unwrap_or(DEFAULT_SCROLL_STEP_RATIO);
        let movement = match args.get("movement").and_then(Value::as_str).map(str::trim) {
            None | Some("exact") => ScrollMovement::Exact,
            Some("flick") => ScrollMovement::Flick,
            Some(_) => {
                return Err(invalid_arg(
                    "scrollUntilVisible movement must be 'exact' or 'flick'.",
                ));
            }
        };
        let center_target = args
            .get("centerTarget")
            .or_else(|| args.get("center_target"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let spinner_grace_ms = args
            .get("spinnerGraceMs")
            .or_else(|| args.get("spinner_grace_ms"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_SCROLL_SPINNER_GRACE_MS);
        let min_visible_ratio = args
            .get("minVisibleRatio")
            .or_else(|| args.get("min_visible_ratio"))
            .and_then(Value::as_f64)
            .unwrap_or(DEFAULT_SCROLL_MIN_VISIBLE_RATIO);
        let expected_foreground_bundle = args
            .get("expectedForegroundBundle")
            .or_else(|| args.get("expected_foreground_bundle"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let options = ScrollUntilVisibleOptions {
            target_text,
            target_role,
            target_ref_id,
            direction,
            max_swipes,
            step_ratio,
            movement,
            center_target,
            spinner_grace_ms,
            min_visible_ratio,
            expected_foreground_bundle,
        };
        options.validate().map_err(|_| {
            invalid_arg("scrollUntilVisible requires valid target criteria and bounds.")
        })?;

        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::ScrollUntilVisible { options },
            )
            .await;
        map_receipt(receipt, true)
    }

    pub(super) async fn handle_pinch(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let raw_cx = args
            .get("centerX")
            .or_else(|| args.get("center_x"))
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("pinch requires numeric centerX."))?;
        let raw_cy = args
            .get("centerY")
            .or_else(|| args.get("center_y"))
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("pinch requires numeric centerY."))?;
        let scale = args
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
            .ok_or_else(|| invalid_arg("pinch requires a finite positive scale."))?;
        let span_pt = match args.get("spanPt").or_else(|| args.get("span_pt")) {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_f64()
                    .filter(|n| n.is_finite() && *n > 0.0)
                    .ok_or_else(|| invalid_arg("pinch spanPt must be finite and positive."))?,
            ),
        };
        let duration_ms = args
            .get("durationMs")
            .or_else(|| args.get("duration_ms"))
            .and_then(Value::as_u64)
            .unwrap_or(250);
        let (center_x, center_y) =
            self.diagnostics
                .resolve_point(&binding.device_id, args, raw_cx, raw_cy)?;

        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::Pinch {
                    center_x,
                    center_y,
                    scale,
                    span_pt,
                    duration_ms,
                },
            )
            .await;
        map_receipt(receipt, true)
    }

    pub(super) async fn handle_rotate(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let raw_cx = args
            .get("centerX")
            .or_else(|| args.get("center_x"))
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("rotate requires numeric centerX."))?;
        let raw_cy = args
            .get("centerY")
            .or_else(|| args.get("center_y"))
            .and_then(Value::as_f64)
            .ok_or_else(|| invalid_arg("rotate requires numeric centerY."))?;
        let angle_radians = args
            .get("angleRadians")
            .or_else(|| args.get("angle_radians"))
            .or_else(|| args.get("radians"))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .ok_or_else(|| invalid_arg("rotate requires a finite numeric angleRadians."))?;
        let radius_pt = match args.get("radiusPt").or_else(|| args.get("radius_pt")) {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_f64()
                    .filter(|n| n.is_finite() && *n > 0.0)
                    .ok_or_else(|| invalid_arg("rotate radiusPt must be finite and positive."))?,
            ),
        };
        let duration_ms = args
            .get("durationMs")
            .or_else(|| args.get("duration_ms"))
            .and_then(Value::as_u64)
            .unwrap_or(250);
        let (center_x, center_y) =
            self.diagnostics
                .resolve_point(&binding.device_id, args, raw_cx, raw_cy)?;

        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::Rotate {
                    center_x,
                    center_y,
                    angle_radians,
                    radius_pt,
                    duration_ms,
                },
            )
            .await;
        map_receipt(receipt, true)
    }
}
