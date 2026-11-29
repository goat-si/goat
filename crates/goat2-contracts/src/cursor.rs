//! The agent cursor snapshot every drawing surface shares (Part 3, lane P3-K).
//!
//! Source: GOAT v1 `packages/contracts/src/computerUseOverlay.ts:20-26,41-65` @ 916b5ccc1b2
//! (`ComputerUseOverlayPoint`, `AgentCursorState`, `AgentCursorOwner`, `AgentCursorSnapshot`).
//! GOAT 2 adds the point (v1 sent it only to the macOS overlay; PRD `part3/cursor.md` makes every
//! surface use the same fraction), a label and the needs-you flag.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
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

/// v1 `AgentCursorSnapshot` plus the GOAT 2 point, label and needs-you flag.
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
    fn usage_percent_outside_range_is_refused() {
        let text = r#"{"id":"w","kind":"weekly","label":"Weekly","usedPercent":100.5}"#;
        assert!(serde_json::from_str::<crate::ProviderUsageWindow>(text).is_err());
    }
}
