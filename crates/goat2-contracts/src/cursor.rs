//! The agent cursor snapshot every drawing surface shares (Part 3, lane P3-K).
//!
//! Source: GOAT v1 `packages/contracts/src/computerUseOverlay.ts:20-26,41-65` @ 916b5ccc1b2
//! (`ComputerUseOverlayPoint`, `AgentCursorState`, `AgentCursorOwner`, `AgentCursorSnapshot`).
//! GOAT 2 adds the point (v1 sent it only to the macOS overlay; PRD `part3/cursor.md` makes every
//! surface use the same fraction), a label and the needs-you flag.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ts_rs::TS;

use crate::ids::RunId;

crate::open_enum! {
    /// v1 `AgentCursorState`. The host alone decides the phase; a cell script cannot set it.
    pub enum AgentCursorPhase {
    Moving => "moving",
    Acting => "acting",
    Thinking => "thinking",
    Resting => "resting",
    Yielded => "yielded",
    Hidden => "hidden",
    }
}

crate::open_enum! {
    /// Host-owned semantic verb shown beside the live mirroring cursor (e.g. `Looking`, `Clicking`,
    /// `Typing`, `Scrolling`, `Swiping`, `Navigating`). Forward-tolerant open enum.
    pub enum AgentCursorAction {
    Looking => "looking",
    Clicking => "clicking",
    Typing => "typing",
    Scrolling => "scrolling",
    Swiping => "swiping",
    Navigating => "navigating",
    }
}

/// v1 `AgentCursorOwner`: who owns the cursor and which update this is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentCursorOwner {
    /// The machine (v1 `EnvironmentId`).
    pub environment_id: String,
    pub run_id: RunId,
    pub turn_id: String,
    /// The tab or app window the cursor is drawn over.
    pub target_id: String,
    /// Bumped when the owner changes; a lower generation is stale.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
    /// Bumped on every update within a generation; a lower sequence is stale.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub sequence: u64,
}

/// v1 `ComputerUseOverlayPoint`: the cursor's place as a fraction (0 to 1) of the target's
/// width and height. Each surface (browser panel, phone letterbox, recording, native overlay) maps
/// it onto its own size, so all of them draw the same point.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentCursorPoint {
    #[serde(with = "crate::serde_util::fraction")]
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub fx: f64,
    #[serde(with = "crate::serde_util::fraction")]
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub fy: f64,
}

/// Normalized target bounding box highlight as fractions of the target's width and height.
/// Guaranteed finite, non-empty (`fw > 0`, `fh > 0`), and strictly inside `[0, 1] x [0, 1]`
/// (`fx + fw <= 1.0` and `fy + fh <= 1.0`).
#[derive(Debug, Clone, Copy, PartialEq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentCursorBounds {
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub fx: f64,
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub fy: f64,
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub fw: f64,
    #[ts(as = "f64")]
    #[schemars(with = "f64", range(min = 0.0, max = 1.0))]
    pub fh: f64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAgentCursorBounds {
    #[serde(with = "crate::serde_util::fraction")]
    fx: f64,
    #[serde(with = "crate::serde_util::fraction")]
    fy: f64,
    #[serde(with = "crate::serde_util::fraction")]
    fw: f64,
    #[serde(with = "crate::serde_util::fraction")]
    fh: f64,
}

impl AgentCursorBounds {
    /// Validate invariants (`0 <= fx, fy <= 1`, `fw > 0`, `fh > 0`, `fx + fw <= 1`, `fy + fh <= 1`).
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(self.fx.is_finite()
            && self.fy.is_finite()
            && self.fw.is_finite()
            && self.fh.is_finite())
        {
            return Err("agent cursor bounds must be finite");
        }
        if !(0.0..=1.0).contains(&self.fx) || !(0.0..=1.0).contains(&self.fy) {
            return Err("agent cursor bounds origin must be within 0..=1");
        }
        if !(self.fw > 0.0 && self.fw <= 1.0 && self.fh > 0.0 && self.fh <= 1.0) {
            return Err("agent cursor bounds width and height must be in (0, 1]");
        }
        if self.fx + self.fw > 1.0 || self.fy + self.fh > 1.0 {
            return Err("agent cursor bounds must not extend past 1.0");
        }
        Ok(())
    }

    /// Intersect a viewport-space rectangle `(x, y, w, h)` with `[0, vp_w] x [0, vp_h]` and
    /// normalize it into a validated [`AgentCursorBounds`]. Returns `None` if any value is
    /// non-finite, the viewport is non-positive, or the clipped intersection is empty.
    pub fn from_viewport_rect(
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        vp_w: f64,
        vp_h: f64,
    ) -> Option<Self> {
        if !(x.is_finite()
            && y.is_finite()
            && w.is_finite()
            && h.is_finite()
            && vp_w.is_finite()
            && vp_h.is_finite()
            && w > 0.0
            && h > 0.0
            && vp_w > 0.0
            && vp_h > 0.0)
        {
            return None;
        }
        let x1 = x.clamp(0.0, vp_w);
        let y1 = y.clamp(0.0, vp_h);
        let x2 = (x + w).clamp(0.0, vp_w);
        let y2 = (y + h).clamp(0.0, vp_h);
        if x2 <= x1 || y2 <= y1 {
            return None;
        }
        let fx = (x1 / vp_w).clamp(0.0, 1.0);
        let fy = (y1 / vp_h).clamp(0.0, 1.0);
        let mut fw = ((x2 - x1) / vp_w).min(1.0 - fx);
        let mut fh = ((y2 - y1) / vp_h).min(1.0 - fy);
        while fx + fw > 1.0 && fw > 0.0 {
            fw = (fw - f64::EPSILON).max(0.0);
        }
        while fy + fh > 1.0 && fh > 0.0 {
            fh = (fh - f64::EPSILON).max(0.0);
        }
        let candidate = Self { fx, fy, fw, fh };
        candidate.validate().ok()?;
        Some(candidate)
    }
}

impl Serialize for AgentCursorBounds {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.validate().map_err(serde::ser::Error::custom)?;
        RawAgentCursorBounds {
            fx: self.fx,
            fy: self.fy,
            fw: self.fw,
            fh: self.fh,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for AgentCursorBounds {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawAgentCursorBounds::deserialize(deserializer)?;
        let bounds = Self {
            fx: raw.fx,
            fy: raw.fy,
            fw: raw.fw,
            fh: raw.fh,
        };
        bounds.validate().map_err(serde::de::Error::custom)?;
        Ok(bounds)
    }
}

/// Normalized start-to-end gesture vector for drag / swipe trail overlays.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentCursorTrail {
    pub from: AgentCursorPoint,
    pub to: AgentCursorPoint,
}

/// v1 `AgentCursorSnapshot` plus the GOAT 2 point, label, needs-you flag, and live mirroring
/// action / target-bounds / swipe-trail telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentCursorSnapshot {
    pub identity: AgentCursorOwner,
    pub phase: AgentCursorPhase,
    /// Absent while hidden or yielded, or before the first action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub point: Option<AgentCursorPoint>,
    /// Short text beside the cursor (the bot or agent name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    /// The agent is waiting on a person; drawn in the needs-you colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub needs_you: Option<bool>,
    /// Current live mirroring verb (`looking`, `clicking`, `typing`, `scrolling`, `swiping`, `navigating`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub action: Option<AgentCursorAction>,
    /// Normalized target element bounding box highlighted while acting on a matched element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_bounds: Option<AgentCursorBounds>,
    /// Normalized drag or swipe trail vector rendered over the live mirroring surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub swipe_trail: Option<AgentCursorTrail>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_outside_zero_to_one_is_refused_both_ways() {
        for bad in ["-0.01", "1.01", "1e9"] {
            let text = format!(r#"{{"fx": {bad}, "fy": 0.5}}"#);
            assert!(
                serde_json::from_str::<AgentCursorPoint>(&text).is_err(),
                "{bad}"
            );
        }
        let point = AgentCursorPoint {
            fx: f64::NAN,
            fy: 0.5,
        };
        assert!(serde_json::to_string(&point).is_err());
        let edge: AgentCursorPoint = serde_json::from_str(r#"{"fx": 0, "fy": 1}"#).unwrap();
        assert_eq!((edge.fx, edge.fy), (0.0, 1.0));
    }

    #[test]
    fn bounds_rejects_empty_and_out_of_viewport_and_clips_cleanly() {
        for bad in [
            r#"{"fx": 0.5, "fy": 0.5, "fw": 0.0, "fh": 0.2}"#,
            r#"{"fx": 0.5, "fy": 0.5, "fw": 0.2, "fh": 0.0}"#,
            r#"{"fx": 0.8, "fy": 0.2, "fw": 0.3, "fh": 0.2}"#,
            r#"{"fx": 0.2, "fy": 0.9, "fw": 0.2, "fh": 0.2}"#,
            r#"{"fx": -0.1, "fy": 0.2, "fw": 0.2, "fh": 0.2}"#,
        ] {
            assert!(
                serde_json::from_str::<AgentCursorBounds>(bad).is_err(),
                "expected error for {bad}"
            );
        }
        let invalid = AgentCursorBounds {
            fx: 0.7,
            fy: 0.1,
            fw: 0.5,
            fh: 0.2,
        };
        assert!(serde_json::to_string(&invalid).is_err());

        // Viewport intersection clips overhanging rectangles cleanly and drops fully offscreen rects.
        assert!(
            AgentCursorBounds::from_viewport_rect(-100.0, 10.0, 50.0, 20.0, 1000.0, 500.0)
                .is_none()
        );
        assert!(
            AgentCursorBounds::from_viewport_rect(1000.0, 10.0, 50.0, 20.0, 1000.0, 500.0)
                .is_none()
        );
        let clipped =
            AgentCursorBounds::from_viewport_rect(-50.0, 450.0, 250.0, 150.0, 1000.0, 500.0)
                .expect("clipped bounds");
        assert!((clipped.fx - 0.0).abs() < 1e-12);
        assert!((clipped.fy - 0.9).abs() < 1e-12);
        assert!((clipped.fw - 0.2).abs() < 1e-12);
        assert!((clipped.fh - 0.1).abs() < 1e-12);
        assert!(clipped.fx + clipped.fw <= 1.0);
        assert!(clipped.fy + clipped.fh <= 1.0);
    }

    #[test]
    fn snapshot_optional_mirroring_fields_are_backward_compatible() {
        let legacy = r#"{
            "identity": {
                "environmentId": "local",
                "runId": "run-1",
                "turnId": "turn-1",
                "targetId": "tab-1",
                "generation": 1,
                "sequence": 2
            },
            "phase": "moving",
            "point": { "fx": 0.25, "fy": 0.5 }
        }"#;
        let parsed: AgentCursorSnapshot = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.action, None);
        assert_eq!(parsed.target_bounds, None);
        assert_eq!(parsed.swipe_trail, None);

        let rich = AgentCursorSnapshot {
            action: Some(AgentCursorAction::Swiping),
            target_bounds: Some(AgentCursorBounds {
                fx: 0.2,
                fy: 0.3,
                fw: 0.4,
                fh: 0.2,
            }),
            swipe_trail: Some(AgentCursorTrail {
                from: AgentCursorPoint { fx: 0.25, fy: 0.5 },
                to: AgentCursorPoint { fx: 0.75, fy: 0.5 },
            }),
            ..parsed
        };
        let encoded = serde_json::to_string(&rich).unwrap();
        let decoded: AgentCursorSnapshot = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, rich);
    }

    #[test]
    fn usage_percent_outside_range_is_refused() {
        let text = r#"{"id":"w","kind":"weekly","label":"Weekly","usedPercent":100.5}"#;
        assert!(serde_json::from_str::<crate::ProviderUsageWindow>(text).is_err());
    }
}
