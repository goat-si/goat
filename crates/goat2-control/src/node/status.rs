use super::*;

impl ControlNode {
    /// How many times the Home hand-back task looked at this node's metrics (tests: it looks only
    /// while there is a hand-back to follow).
    #[doc(hidden)]
    pub fn reclaim_looks(&self) -> u64 {
        self.reclaim_looks
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// This node's view of the record, for Settings › Home (see [`crate::status`]); None while the
    /// node shuts down. Evaluated on
    /// the node's own runtime: the ages come from its clock, and a caller on another runtime would
    /// read them as 0.
    pub async fn status(&self) -> Option<crate::status::ControlStatus> {
        let v = StatusView {
            id: self.id,
            lineage: self.lineage.clone(),
            raft: self.raft.clone(),
            state: self.state.clone(),
            superseded_by: self.superseded.borrow().clone(),
            witness: self.witness.is_some(),
            hand_back: *self.hand_back.borrow(),
        };
        // None while the node's runtime shuts down.
        self.rt.spawn(build_status(v)).await.ok()
    }

    /// This replica's applied state, unconfirmed (see [`Self::check_fence`] for a confirmed
    /// answer). Once [`Self::superseded`] is set the state is frozen at the old record: the host
    /// checks that first and reads the newer record instead.
    pub async fn read<R>(&self, f: impl FnOnce(&ControlState) -> R) -> R {
        self.state.read(f).await
    }

    /// Read the currently applied record for synchronous admission. The callback
    /// must be short, nonblocking and must not re-enter this store. This does
    /// not confirm a lease or replace a quorum check.
    pub fn read_applied<R>(&self, f: impl FnOnce(&ControlState) -> R) -> R {
        self.state.read_applied(f)
    }

    /// [`Self::read`] without waiting: None while the state machine is busy applying an entry.
    pub fn try_read<R>(&self, f: impl FnOnce(&ControlState) -> R) -> Option<R> {
        self.state.try_read(f)
    }

    /// What this node's own Raft metrics say now, read without waiting (the fleet snapshot,
    /// P4-15). The rules are [`Self::status`]'s: a follower names a leader only after a recent
    /// contact, and a leader counts a majority only while openraft's CheckQuorum lets it write.
    pub fn metrics_view(&self) -> MetricsView {
        let m = self.raft.metrics().borrow_watched().clone();
        let config = self.raft.config();
        let membership = m.membership_config.membership();
        let leading = m.state == ServerState::Leader;
        let voter_ids: std::collections::BTreeSet<NodeId> = membership.voter_ids().collect();
        let machine_of = |id: NodeId| membership.get_node(&id).map(|n| n.addr.clone());
        let mut voters: Vec<MachineId> =
            voter_ids.iter().filter_map(|&id| machine_of(id)).collect();
        voters.sort();
        voters.dedup();
        let mut learners: Vec<MachineId> = membership
            .non_write_voter_ids()
            .filter(|id| !voter_ids.contains(id))
            .filter_map(machine_of)
            .filter(|machine| !voters.contains(machine))
            .collect();
        learners.sort();
        learners.dedup();
        // The same rule as [`Self::status`], but only for a node the membership names: a node
        // not yet initialized, or removed, has no role at all.
        let role = if voter_ids.contains(&self.id) {
            Some(if self.witness.is_some() {
                crate::status::MemberRole::Witness
            } else {
                crate::status::MemberRole::Voter
            })
        } else {
            membership
                .non_write_voter_ids()
                .any(|id| id == self.id)
                .then_some(crate::status::MemberRole::Learner)
        };
        MetricsView {
            term: m.current_term,
            leader: fresh_leader(&m, config, leading).and_then(machine_of),
            leading,
            quorum_fresh: quorum_fresh(&m, config, self.id, &voter_ids),
            voters,
            learners,
            role,
        }
    }

    /// The voters are being changed and the change has not ended yet.
    pub fn voters_changing(&self) -> bool {
        let metrics = self.raft.metrics();
        let m = metrics.borrow_watched();
        m.membership_config.membership().get_joint_config().len() > 1
    }

    /// Only explicit unmatched replication progress on this leader counts.
    /// Return the membership index as well, so a re-admission starts over.
    pub fn unmatched_learner(&self, term: u64, machine: &str) -> Option<(NodeId, u64)> {
        let metrics = self.raft.metrics();
        let m = metrics.borrow_watched();
        if m.state != ServerState::Leader
            || m.current_term != term
            || m.membership_config != m.committed_membership_config
        {
            return None;
        }
        let membership = &m.committed_membership_config;
        let id = membership.nodes().find(|(_, node)| node.addr == machine)?.0;
        if membership.voter_ids().any(|v| v == *id) || m.replication.as_ref()?.get(id)?.is_some() {
            return None;
        }
        Some((*id, membership.log_id().as_ref()?.index()))
    }

    pub fn id(&self) -> NodeId {
        self.id
    }

    /// The openraft handle, for metrics and triggers. Membership changes go through
    /// [`Self::add_learner`] and [`Self::set_voters`] only: they refuse a superseded record,
    /// seal a new lineage's carried state first and keep the voter count odd.
    pub fn raft(&self) -> &Raft {
        &self.raft
    }

    pub async fn shutdown(&self) {
        let _ = self.raft.shutdown().await;
    }

    /// Leader only: waits, at most `within`, until every one of `peers` this leader heard from
    /// within the answer window and that trails its log by at most [`SETTLE_MAX_GAP`] entries has
    /// the whole log as of the call. A member counts as caught up only once its matched index reaches the
    /// leader's last log index, so for a moment after every commit a healthy learner looks
    /// offline; a leader that judges who is online right after its own write (#6215) waits here
    /// for those entries instead. A silent or far-behind member is not waited for. Returns whether
    /// every such member caught up (true on a follower, or with nothing to wait for).
    pub async fn settle_followers(
        &self,
        peers: &std::collections::BTreeSet<NodeId>,
        within: std::time::Duration,
    ) -> bool {
        let (raft, id, peers) = (self.raft.clone(), self.id, peers.clone());
        // The heartbeat ages come from the node's own clock, as in [`Self::status`].
        let settle = async move {
            let m = raft.metrics().borrow_watched().clone();
            let Some(last) = m.last_log_index.filter(|_| m.state == ServerState::Leader) else {
                return true;
            };
            let window = answer_window(raft.config());
            let matched = |m: &openraft::RaftMetrics<TypeConfig>, peer: &NodeId| {
                m.replication
                    .as_ref()
                    .and_then(|r| r.get(peer).cloned().flatten())
                    .map(|l| l.index())
            };
            let lagging: Vec<NodeId> = m
                .replication
                .iter()
                .flat_map(|r| r.keys().copied())
                .filter(|peer| *peer != id && peers.contains(peer))
                .filter(|peer| {
                    matched(&m, peer).is_some_and(|i| i < last && last - i <= SETTLE_MAX_GAP)
                        && m.heartbeat
                            .as_ref()
                            .and_then(|h| h.get(peer).cloned().flatten())
                            .is_some_and(|t| t.elapsed() < window)
                })
                .collect();
            lagging.is_empty()
                || raft
                    .wait(Some(within))
                    .metrics(
                        |now| {
                            now.state == ServerState::Leader
                                && lagging
                                    .iter()
                                    .all(|peer| matched(now, peer).is_some_and(|i| i >= last))
                        },
                        "followers settle",
                    )
                    .await
                    .is_ok()
        };
        self.rt.spawn(settle).await.unwrap_or(false)
    }
}

/// The most entries a heard member may trail the leader by and still be waited for in
/// [`ControlNode::settle_followers`]: the few a write just committed, not a learner still copying
/// the log.
pub const SETTLE_MAX_GAP: u64 = 32;

/// What [`ControlNode::status`] reads, moved onto the node's runtime.
struct StatusView {
    id: NodeId,
    lineage: LineageId,
    raft: Raft,
    state: StateMachineStore,
    superseded_by: Option<LineageId>,
    witness: bool,
    hand_back: Option<crate::reclaim::HandBack>,
}

/// One node's Raft metrics as [`ControlNode::metrics_view`] reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricsView {
    pub term: u64,
    /// The machine leading now, if this node leads or heard from it within the answer window.
    pub leader: Option<MachineId>,
    pub leading: bool,
    /// This node leads and a majority acked it recently (always true for a lone voter); false on
    /// a follower.
    pub quorum_fresh: bool,
    /// Voting machines, sorted, each once.
    pub voters: Vec<MachineId>,
    /// Machines that receive the record without a vote, sorted, each once, none of them a voter.
    pub learners: Vec<MachineId>,
    /// This node's own role; None while the membership does not name it.
    pub role: Option<crate::status::MemberRole>,
}

/// How long a voter may stay silent and still count as answering.
fn answer_window(config: &Config) -> std::time::Duration {
    std::time::Duration::from_millis(config.election_timeout_max + 2 * config.heartbeat_interval)
}

/// A follower keeps naming its last leader after it is gone: only a recent contact counts.
fn fresh_leader(
    m: &openraft::RaftMetrics<TypeConfig>,
    config: &Config,
    leading: bool,
) -> Option<NodeId> {
    m.current_leader.filter(|_| {
        leading
            || m.last_leader_contact
                .as_ref()
                .is_some_and(|t| t.elapsed() < answer_window(config))
    })
}

/// openraft's own rule (CheckQuorum, proposer/leader.rs): a leader writes while a quorum acked
/// within election max, and always as the only voter.
fn quorum_fresh(
    m: &openraft::RaftMetrics<TypeConfig>,
    config: &Config,
    id: NodeId,
    voters: &std::collections::BTreeSet<NodeId>,
) -> bool {
    m.state == ServerState::Leader
        && (voters.len() == 1 && voters.contains(&id)
            || m.last_quorum_acked.as_ref().is_some_and(|t| {
                t.elapsed() < std::time::Duration::from_millis(config.election_timeout_max)
            }))
}

async fn build_status(v: StatusView) -> crate::status::ControlStatus {
    use crate::status::{
        ControlStatus, MemberRole, MemberStatus, PauseReason, Quorum, TimingsView, Writes,
    };
    let m = v.raft.metrics().borrow_watched().clone();
    let (home, recovered_from) = v
        .state
        .read(|s| (s.home.clone(), s.recovered_from.clone()))
        .await;
    let superseded_by = v.superseded_by.clone();
    let config = v.raft.config();
    let membership = m.membership_config.membership();
    let leading = m.state == ServerState::Leader;
    let answer_window = answer_window(config);
    let heard = |id: &NodeId| -> Option<std::time::Duration> {
        if *id == v.id {
            return Some(std::time::Duration::ZERO);
        }
        m.heartbeat
            .as_ref()?
            .get(id)
            .cloned()
            .flatten()
            .map(|t| t.elapsed())
    };
    let machine_of = |id: NodeId| membership.get_node(&id).map(|n| n.addr.clone());
    let voters: std::collections::BTreeSet<NodeId> = membership.voter_ids().collect();
    let leader_id = fresh_leader(&m, config, leading);
    // During a membership change the newest config is the one being moved to.
    let newest: std::collections::BTreeSet<NodeId> = membership
        .get_joint_config()
        .last()
        .cloned()
        .unwrap_or_default();
    let mut members: Vec<MemberStatus> = membership
        .nodes()
        .map(|(id, node)| MemberStatus {
            node_id: *id,
            machine: node.addr.clone(),
            voter: voters.contains(id),
            leading: leader_id == Some(*id),
            last_heard_ms: leading
                .then(|| heard(id).map(|d| d.as_millis() as u64))
                .flatten(),
            caught_up: leading.then(|| {
                *id == v.id
                    || m.replication
                        .as_ref()
                        .and_then(|r| r.get(id).cloned().flatten())
                        .map(|l| l.index())
                        >= m.last_log_index
            }),
        })
        .collect();
    members.sort_by_key(|s| (!s.voter, s.node_id));
    let quorum = leading.then(|| Quorum {
        voters: newest.len(),
        answering: newest
            .iter()
            .filter(|v| heard(v).is_some_and(|d| d < answer_window))
            .count(),
        needed: newest.len() / 2 + 1,
    });
    let quorum_fresh = quorum_fresh(&m, config, v.id, &voters);
    let writes = if superseded_by.is_some() {
        Writes::Paused {
            reason: PauseReason::Superseded,
        }
    } else if leader_id.is_none() {
        Writes::Paused {
            reason: PauseReason::NoLeader,
        }
    } else if leading && !quorum_fresh {
        Writes::Paused {
            reason: PauseReason::TooFewAnswering,
        }
    } else {
        Writes::Open
    };
    let leader = leader_id.and_then(machine_of);
    let role = if !voters.contains(&v.id) {
        MemberRole::Learner
    } else if v.witness {
        MemberRole::Witness
    } else {
        MemberRole::Voter
    };
    ControlStatus {
        node_id: v.id,
        role,
        lineage: v.lineage.clone(),
        recovered_from,
        superseded_by,
        standing_in: leader.is_some() && home.is_some() && leader != home,
        home,
        leader,
        members,
        quorum,
        writes,
        hand_back: if leading { v.hand_back } else { None },
        timings: TimingsView {
            heartbeat_ms: config.heartbeat_interval,
            election_min_ms: config.election_timeout_min,
            election_max_ms: config.election_timeout_max,
            reclaim_stable_ms: crate::reclaim::RECLAIM_STABLE.as_millis() as u64,
            flap_window_ms: crate::reclaim::FLAP_WINDOW.as_millis() as u64,
        },
    }
}
