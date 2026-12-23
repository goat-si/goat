//! What the agents on a machine use, and where a machine under pressure could move one.

use super::*;
use crate::ThreadId;

/// Agents named on one [HostSample] at most.
pub const HOST_TOP_AGENTS_MAX: usize = 8;

/// What one agent's processes use on its machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostAgentLoad {
    pub thread_id: ThreadId,
    #[schemars(length(max = 240))]
    pub title: String,
    pub provider_id: String,
    /// Share of one processor core, so several busy cores read above 100.
    #[serde(deserialize_with = "read_percent")]
    #[schemars(range(min = 0.0))]
    pub cpu_percent: f32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub memory_rss_bytes: u64,
    /// The thread can continue on another machine. The owner checks again before it moves one.
    pub movable: bool,
}

fn read_percent<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let value = f32::deserialize(d)?;
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(serde::de::Error::custom("invalid cpuPercent"))
    }
}

crate::open_enum! {
    /// Whether a machine under pressure has a healthier one to move an agent to.
    pub enum HostOffloadDecision {
        Offload => "offload",
        StayLocal => "stay_local",
    }
}

/// The offload planner's answer for one machine under pressure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostOffloadRecommendation {
    pub decision: HostOffloadDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub target_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub target_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "f64")]
    pub health_margin: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub target_relayed: Option<bool>,
    /// The planner's stable code: `recommended`, or why the work stays (`no_candidates`, ...).
    pub reason: String,
    pub eligible_peer_count: u32,
}

crate::open_enum! {
    /// How far a move to another machine is.
    pub enum ThreadOffloadPhase {
        Checking => "checking",
        Stopping => "stopping",
        Transferring => "transferring",
        Starting => "starting",
        Moved => "moved",
        Failed => "failed",
        Abandoned => "abandoned",
    }
}

/// `offload_thread`'s answer. A move outlives one request: sending the frame again reads its phase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadOffloadResult {
    pub thread_id: ThreadId,
    pub target_node_id: String,
    pub phase: ThreadOffloadPhase,
    /// The continuation on the target, once `moved`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ThreadId")]
    pub new_thread_id: Option<ThreadId>,
    /// Why it failed, or what to know about an unknown outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub message: Option<String>,
}
