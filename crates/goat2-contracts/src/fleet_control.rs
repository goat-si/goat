//! Control-record metadata in the fleet snapshot (P4-15): who leads the replicated control record,
//! which machine is Home, the voter set and whether a majority answers. Additive and absent-only:
//! a host without a running control record sends neither field, and readers built before these
//! fields ignore them.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ts_rs::TS;

/// Most voter ids a control-plane or Home entry lists.
pub const MAX_FLEET_CONTROL_VOTERS: usize = 64;
/// Longest machine id (Unicode scalar values) in these entries.
pub const MAX_FLEET_CONTROL_ID_CHARS: usize = 256;
/// Longest error text (Unicode scalar values); the host shortens longer text before sending.
pub const MAX_FLEET_CONTROL_ERROR_CHARS: usize = 512;

crate::open_enum! {
    /// The control record as this host sees it. The words match the web's fleetControlMeta reader.
    pub enum FleetControlPlaneState {
        /// A leader is known and, where this host can tell, a majority answers it.
        Healthy => "healthy",
        /// No leader yet: an election runs or too few voters reach each other.
        NoLeader => "no_leader",
        /// This host leads but too few voters answer it; changes are paused.
        QuorumLost => "quorum_lost",
        /// The Pen service stream that carries the record is reconnecting.
        Reconnecting => "reconnecting",
        /// A newer Home replaced this record; nothing here is current.
        Superseded => "superseded",
        /// The control record failed to start or stopped with an error.
        Failed => "failed",
    }
}

crate::open_enum! {
    /// This host's own place in the control record's membership.
    pub enum FleetControlRole {
        /// Votes and may lead.
        Voter => "voter",
        /// Votes, never campaigns; only the witness itself knows it is one.
        Witness => "witness",
        /// Receives the record without a vote.
        Learner => "learner",
    }
}

/// `FleetSnapshot.controlPlane`. Machine ids are device ids (`MachineRef.nodeId`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetControlPlane {
    pub state: FleetControlPlaneState,
    /// The Raft term this host last saw; absent when the record is not running.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "Option<u64>")]
    pub term: Option<u64>,
    /// The machine leading now, when this host heard from it recently.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub leader_node_id: Option<String>,
    /// The Home machine (the preferred leader), once set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub home_node_id: Option<String>,
    /// Voting machines, sorted, each once, at most [MAX_FLEET_CONTROL_VOTERS].
    #[serde(default, serialize_with = "voters_write")]
    #[schemars(length(max = 64), extend("uniqueItems" = true), inner(length(min = 1, max = 256)))]
    pub voter_node_ids: Vec<String>,
    /// Members that receive the record without a vote (configured Raft learners), sorted, each once,
    /// at most [MAX_FLEET_CONTROL_VOTERS]; absent when empty. The host writes them disjoint from
    /// `voterNodeIds`. This lists replicas of the record, not every machine linked to the mesh.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "voters_write"
    )]
    #[ts(optional, as = "Option<Vec<String>>")]
    #[schemars(length(max = 64), extend("uniqueItems" = true), inner(length(min = 1, max = 256)))]
    pub learner_node_ids: Vec<String>,
    /// Targets the coordinator currently permits for a Hub switch. An empty list explicitly
    /// disables switching. Absent on hosts without coordinated switching.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "switch_targets_write"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>", length(max = 64), extend("uniqueItems" = true), inner(length(min = 1, max = 256)))]
    pub switchable_node_ids: Option<Vec<String>>,
    /// Machines that hold a verified, current standby copy of the bots. Empty when none does; absent
    /// on hosts that do not report it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "switch_targets_write"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>", length(max = 64), extend("uniqueItems" = true), inner(length(min = 1, max = 256)))]
    pub standby_copy_node_ids: Option<Vec<String>>,
    /// This host's own role, while it is a member of a running record; absent otherwise (null is
    /// invalid).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "FleetControlRole")]
    pub role: Option<FleetControlRole>,
    /// Whether a majority of voters answers. Only a leader can tell; absent elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub has_quorum: Option<bool>,
    /// Whether the Pen `goat2-raft` service stream is registered; absent when not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub raft_service_healthy: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub superseded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 512))]
    pub error: Option<String>,
}

/// `FleetSnapshot.home`: the Home machine and the voters behind it. Sent only once Home is set. The
/// shape is the one the web's fleetControlMeta reader and its fixtures use (`voterCount` required).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetHome {
    #[schemars(length(min = 1, max = 256))]
    pub node_id: String,
    /// Voters in the record, at most [MAX_FLEET_CONTROL_VOTERS]. The host writes it equal to
    /// `voterNodeIds.length` when it sends the ids; readers do not refuse a mismatch (JSON Schema
    /// cannot express it, so serde, the schema and the web reader all accept the same documents).
    #[schemars(range(max = 64))]
    pub voter_count: u32,
    /// Sorted, each once, at most [MAX_FLEET_CONTROL_VOTERS]; absent when empty.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "voters_write"
    )]
    #[ts(optional, as = "Option<Vec<String>>")]
    #[schemars(length(max = 64), extend("uniqueItems" = true), inner(length(min = 1, max = 256)))]
    pub voter_node_ids: Vec<String>,
    /// The control record is healthy as this host sees it; absent when it cannot tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub healthy: Option<bool>,
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_FLEET_CONTROL_ID_CHARS
        && !id.chars().any(char::is_control)
}

/// Voter ids are sorted, unique, bounded and well formed.
pub fn fleet_voters_ok(ids: &[String]) -> bool {
    ids.len() <= MAX_FLEET_CONTROL_VOTERS
        && ids.iter().all(|id| id_ok(id))
        && ids.windows(2).all(|w| w[0] < w[1])
}

fn voters_write<S: Serializer>(ids: &[String], serializer: S) -> Result<S::Ok, S::Error> {
    if !fleet_voters_ok(ids) {
        return Err(serde::ser::Error::custom("invalid voter ids"));
    }
    ids.serialize(serializer)
}

fn switch_targets_write<S: Serializer>(
    ids: &Option<Vec<String>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match ids {
        Some(ids) => voters_write(ids, serializer),
        None => serializer.serialize_none(),
    }
}

impl<'de> Deserialize<'de> for FleetControlPlane {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            state: FleetControlPlaneState,
            #[serde(default, with = "crate::serde_util::safe_u64_opt")]
            term: Option<u64>,
            #[serde(default)]
            leader_node_id: Option<String>,
            #[serde(default)]
            home_node_id: Option<String>,
            #[serde(default)]
            voter_node_ids: Vec<String>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            learner_node_ids: Option<Vec<String>>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            switchable_node_ids: Option<Vec<String>>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            standby_copy_node_ids: Option<Vec<String>>,
            #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
            role: Option<FleetControlRole>,
            #[serde(default)]
            has_quorum: Option<bool>,
            #[serde(default)]
            raft_service_healthy: Option<bool>,
            #[serde(default)]
            superseded: bool,
            #[serde(default)]
            error: Option<String>,
        }
        let invalid = || serde::de::Error::custom("invalid FleetControlPlane");
        let r = Raw::deserialize(d).map_err(|_| invalid())?;
        let ids_ok = [&r.leader_node_id, &r.home_node_id]
            .into_iter()
            .flatten()
            .all(|id| id_ok(id));
        let error_ok = r
            .error
            .as_ref()
            .is_none_or(|e| e.chars().count() <= MAX_FLEET_CONTROL_ERROR_CHARS);
        let learner_node_ids = r.learner_node_ids.unwrap_or_default();
        if !ids_ok
            || !error_ok
            || !fleet_voters_ok(&r.voter_node_ids)
            || !fleet_voters_ok(&learner_node_ids)
            || [&r.switchable_node_ids, &r.standby_copy_node_ids]
                .into_iter()
                .flatten()
                .any(|ids| !fleet_voters_ok(ids))
        {
            return Err(invalid());
        }
        Ok(Self {
            state: r.state,
            term: r.term,
            leader_node_id: r.leader_node_id,
            home_node_id: r.home_node_id,
            voter_node_ids: r.voter_node_ids,
            learner_node_ids,
            switchable_node_ids: r.switchable_node_ids,
            standby_copy_node_ids: r.standby_copy_node_ids,
            role: r.role,
            has_quorum: r.has_quorum,
            raft_service_healthy: r.raft_service_healthy,
            superseded: r.superseded,
            error: r.error,
        })
    }
}

impl<'de> Deserialize<'de> for FleetHome {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            node_id: String,
            voter_count: u32,
            #[serde(default)]
            voter_node_ids: Vec<String>,
            #[serde(default)]
            healthy: Option<bool>,
        }
        let invalid = || serde::de::Error::custom("invalid FleetHome");
        let r = Raw::deserialize(d).map_err(|_| invalid())?;
        let count_ok = r.voter_count as usize <= MAX_FLEET_CONTROL_VOTERS;
        if !id_ok(&r.node_id) || !fleet_voters_ok(&r.voter_node_ids) || !count_ok {
            return Err(invalid());
        }
        Ok(Self {
            node_id: r.node_id,
            voter_count: r.voter_count,
            voter_node_ids: r.voter_node_ids,
            healthy: r.healthy,
        })
    }
}

/// Shortens `text` to at most [MAX_FLEET_CONTROL_ERROR_CHARS] scalar values, on a char boundary.
pub fn fleet_control_error(text: &str) -> String {
    text.chars().take(MAX_FLEET_CONTROL_ERROR_CHARS).collect()
}
