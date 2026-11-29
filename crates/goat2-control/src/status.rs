//! What a node can tell about the control record, for Settings › Home and the Fleet mesh row
//! (lane R-E, Paper J6 "Settings › Machines › Home"). Built from this node's own view: the
//! leader knows who answers; a follower knows who leads.

use serde::{Deserialize, Serialize};

use crate::reclaim::HandBack;
use crate::state::{LineageId, MachineId, RecoveredFrom};
use crate::types::NodeId;

/// One node's view of the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlStatus {
    /// This node.
    pub node_id: NodeId,
    pub role: MemberRole,
    pub lineage: LineageId,
    /// Set on a record started as a new Home: the record it came from and how far it got.
    pub recovered_from: Option<RecoveredFrom>,
    /// This record was replaced by a newer lineage; nothing here is current.
    pub superseded_by: Option<LineageId>,
    /// The Home machine (the preferred leader), once set.
    pub home: Option<MachineId>,
    /// The machine leading now, if this node knows one.
    pub leader: Option<MachineId>,
    /// A machine other than Home leads.
    pub standing_in: bool,
    /// Voters first, then learners, each once.
    pub members: Vec<MemberStatus>,
    /// Voters answering the leader; only the leader knows.
    pub quorum: Option<Quorum>,
    /// Whether a change made now would be written, and why not.
    pub writes: Writes,
    /// How handing the lead back to Home is going; only a leader standing in for Home knows.
    pub hand_back: Option<HandBack>,
    pub timings: TimingsView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemberRole {
    /// Votes and may lead.
    Voter,
    /// Votes, never campaigns (only this node knows it is one).
    Witness,
    /// Receives the record, does not vote.
    Learner,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberStatus {
    pub node_id: NodeId,
    pub machine: MachineId,
    pub voter: bool,
    pub leading: bool,
    /// Since the leader last heard from it (the leader itself: 0); only the leader knows.
    pub last_heard_ms: Option<u64>,
    /// It has every entry the leader has; only the leader knows.
    pub caught_up: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quorum {
    pub voters: usize,
    /// Voters (the leader included) heard within the answering window.
    pub answering: usize,
    /// Answering voters that make a majority.
    pub needed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Writes {
    /// This node leads with a majority answering, or a leader is known to forward to.
    Open,
    /// Paused: the UI shows "Changes paused: <reason>".
    Paused { reason: PauseReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PauseReason {
    /// No leader yet (an election is running, or too few voters reach each other).
    NoLeader,
    /// This node leads but too few voters answer it.
    TooFewAnswering,
    /// The record was replaced by a newer lineage.
    Superseded,
}

/// The record's timing values (read-only here; PRD home.md 시간 값).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingsView {
    pub heartbeat_ms: u64,
    pub election_min_ms: u64,
    pub election_max_ms: u64,
    /// Home leads again after it is steady this long.
    pub reclaim_stable_ms: u64,
    /// A drop of Home within this window holds the hand-back.
    pub flap_window_ms: u64,
}
