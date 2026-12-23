//! Multi-touch gesture (`pinch`, `rotate`) and bounded `scroll_until_visible` handlers on
//! [`Goat2PhoneEngine`].

use std::ops::RangeInclusive;

use goat2_phone::{
    DEFAULT_SCROLL_MAX_SWIPES, DEFAULT_SCROLL_MIN_VISIBLE_RATIO, DEFAULT_SCROLL_SPINNER_GRACE_MS,
    DEFAULT_SCROLL_STEP_RATIO, MAX_SCROLL_SWIPES, PhoneCommand, ScrollDirection, ScrollMovement,
    ScrollUntilVisibleOptions,
};
use serde_json::{Value, json};

use super::*;

/// The option under the first of `keys` the caller passed. An explicit `null` counts: it is what a
/// `NaN` or `Infinity` becomes on the way from the cell.
fn given<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| args.get(*key))
}

fn text_option(
    args: &Value,
    keys: &[&str],
    message: &'static str,
) -> Result<Option<String>, PhoneError> {
    given(args, keys)
        .map(|value| {
            value
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| invalid_arg(message))
        })
        .transpose()
}

fn number_option(
    args: &Value,
    keys: &[&str],
    valid: impl Fn(f64) -> bool,
    message: &'static str,
) -> Result<Option<f64>, PhoneError> {
    given(args, keys)
        .map(|value| {
            value
                .as_f64()
                .filter(|n| n.is_finite() && valid(*n))
                .ok_or_else(|| invalid_arg(message))
        })
        .transpose()
}

pub(super) fn whole_option(
    args: &Value,
    keys: &[&str],
    range: RangeInclusive<u64>,
    message: &'static str,
) -> Result<Option<u64>, PhoneError> {
    given(args, keys)
        .map(|value| {
            value
                .as_u64()
                .filter(|n| range.contains(n))
                .ok_or_else(|| invalid_arg(message))
        })
        .transpose()
}

fn gesture_duration(args: &Value) -> Result<u64, PhoneError> {
    whole_option(
        args,
        &["durationMs", "duration_ms"],
        1..=30_000,
        "pinch and rotate durationMs must be a whole number from 1 to 30000.",
    )
    .map(|duration| duration.unwrap_or(250))
}

impl Goat2PhoneEngine {
    pub(super) async fn handle_scroll_until_visible(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let text = |keys: &[&str]| {
            text_option(
                args,
                keys,
                "scrollUntilVisible targetText, targetRole, targetRefId and expectedForegroundBundle must be nonempty strings.",
            )
        };
        let ratio = |keys: &[&str], default: f64| {
            number_option(
                args,
                keys,
                |n| n > 0.0 && n <= 1.0,
                "scrollUntilVisible stepRatio and minVisibleRatio must be numbers above 0 and at most 1.",
            )
            .map(|value| value.unwrap_or(default))
        };
        const DIRECTION: &str =
            "scrollUntilVisible direction must be 'down', 'up', 'left', or 'right'.";
        const MOVEMENT: &str = "scrollUntilVisible movement must be 'exact' or 'flick'.";
        let options = ScrollUntilVisibleOptions {
            target_text: text(&["targetText", "target_text", "text"])?,
            target_role: text(&["targetRole", "target_role", "role"])?,
            target_ref_id: text(&["targetRefId", "target_ref_id", "refId", "ref"])?,
            direction: match text_option(args, &["direction"], DIRECTION)?.as_deref() {
                None | Some("down") => ScrollDirection::Down,
                Some("up") => ScrollDirection::Up,
                Some("left") => ScrollDirection::Left,
                Some("right") => ScrollDirection::Right,
                Some(_) => return Err(invalid_arg(DIRECTION)),
            },
            max_swipes: whole_option(
                args,
                &["maxSwipes", "max_swipes"],
                1..=u64::from(MAX_SCROLL_SWIPES),
                "scrollUntilVisible maxSwipes must be a whole number from 1 to 50.",
            )?
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(DEFAULT_SCROLL_MAX_SWIPES),
            step_ratio: ratio(&["stepRatio", "step_ratio"], DEFAULT_SCROLL_STEP_RATIO)?,
            movement: match text_option(args, &["movement"], MOVEMENT)?.as_deref() {
                None | Some("exact") => ScrollMovement::Exact,
                Some("flick") => ScrollMovement::Flick,
                Some(_) => return Err(invalid_arg(MOVEMENT)),
            },
            center_target: match given(args, &["centerTarget", "center_target"]) {
                None => true,
                Some(value) => value.as_bool().ok_or_else(|| {
                    invalid_arg("scrollUntilVisible centerTarget must be a boolean.")
                })?,
            },
            spinner_grace_ms: whole_option(
                args,
                &["spinnerGraceMs", "spinner_grace_ms"],
                0..=60_000,
                "scrollUntilVisible spinnerGraceMs must be a whole number from 0 to 60000.",
            )?
            .unwrap_or(DEFAULT_SCROLL_SPINNER_GRACE_MS),
            min_visible_ratio: ratio(
                &["minVisibleRatio", "min_visible_ratio"],
                DEFAULT_SCROLL_MIN_VISIBLE_RATIO,
            )?,
            expected_foreground_bundle: text(&[
                "expectedForegroundBundle",
                "expected_foreground_bundle",
            ])?,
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
        let snapshot = receipt.snapshot_id.clone();
        let mut reply = map_receipt(receipt, true)?;
        // The matched ref belongs to the scroll's own snapshot, so the next tap must pin that one.
        // A miss names no snapshot: the refs the cell holds are older than it.
        if reply.value.get("found").and_then(Value::as_bool) == Some(true)
            && let Some(snapshot) = snapshot
            && let Some(obj) = reply.value.as_object_mut()
        {
            obj.insert("snapshotId".into(), json!(snapshot.as_str()));
        }
        Ok(reply)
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
        let span_pt = number_option(
            args,
            &["spanPt", "span_pt"],
            |n| n > 0.0,
            "pinch spanPt must be finite and positive.",
        )?;
        let duration_ms = gesture_duration(args)?;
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
        let radius_pt = number_option(
            args,
            &["radiusPt", "radius_pt"],
            |n| n > 0.0,
            "rotate radiusPt must be finite and positive.",
        )?;
        let duration_ms = gesture_duration(args)?;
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
