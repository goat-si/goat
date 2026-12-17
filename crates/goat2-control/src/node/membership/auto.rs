//! One durable intent per automatic fleet. Its desired-state generation is the unique
//! transition ID. A uniform target is the completion record, including after a lost reply.
//! Only the coordinator can submit this reserved key. Peers supply format claims for themselves.
use super::*;
use crate::state::{HubCommand, HubDirty, HubTransfer};
use openraft::storage::RaftStateMachine;
use openraft::type_config::alias::{CommittedLeaderIdOf, LogIdOf, StoredMembershipOf};
use openraft::{EntryPayload, Membership, Precondition};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const INTENT_KEY: &str = "control/auto-membership";
type Voters = BTreeSet<NodeId>;
type Bindings = BTreeMap<NodeId, BasicNode>;
type Messages = BTreeMap<MachineId, String>;
type Leader = CommittedLeaderIdOf<TypeConfig>;
type LogId = LogIdOf<TypeConfig>;

fn refused(reason: impl fmt::Display) -> ProposeError {
    ProposeError::NotConfirmed(reason.to_string())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    base: LogId,
    old: Voters,
    new: Voters,
    nodes: Bindings,
    replacement: Option<HubTransfer>,
}

struct View {
    leader: Leader,
    log: LogId,
    sets: Vec<Voters>,
    nodes: Bindings,
    generation: Option<u64>,
    pending: Option<Intent>,
    transfer: Option<HubTransfer>,
}

impl View {
    fn validate(&self, target: &Voters) -> Result<(), ProposeError> {
        if !matches!(target.len(), 1 | 3 | 5) {
            return Err(ProposeError::VoterCount(target.len()));
        }
        if target.len() < self.sets[0].len() {
            return Err(refused("automatic voter shrink is prohibited"));
        }
        if !target.iter().all(|id| self.nodes.contains_key(id)) {
            return Err(refused("voter must already be admitted"));
        }
        Ok(())
    }

    fn joint(&self) -> Result<&Intent, ProposeError> {
        self.pending
            .as_ref()
            .filter(|_| self.sets.len() == 2)
            .ok_or_else(|| refused("joint entry not applied"))
    }

    // Never trust fields supplied by a remote caller. Reconstruct the complete expected
    // message from local applied state. The coordinator authenticates the transport identity.
    fn messages(&self, lineage: &LineageId, kind: &str) -> Result<Messages, ProposeError> {
        let intent = self.joint()?;
        intent
            .new
            .difference(&intent.old)
            .map(|id| {
                let message = serde_json::to_string(&(
                    kind,
                    lineage,
                    self.leader,
                    self.generation,
                    self.log,
                    intent,
                    id,
                ))
                .map_err(refused)?;
                Ok((self.nodes[id].addr.clone(), message))
            })
            .collect()
    }
}

impl ControlNode {
    /// Begin one promotion or replacement. A returned map contains a challenge per incoming
    /// voter, keyed by authenticated machine. None means the target is already uniform.
    pub async fn auto_begin_voters(
        &self,
        voters: BTreeSet<NodeId>,
    ) -> Result<Option<BTreeMap<String, String>>, ProposeError> {
        self.auto_change(Some(voters)).await
    }

    /// Recover the committed intent even if the leader crashed before appending joint.
    /// Re-collect replies on each attempt. They are bound to the confirmed leadership.
    pub async fn auto_resume_voters(
        &self,
    ) -> Result<Option<BTreeMap<String, String>>, ProposeError> {
        self.auto_change(None).await
    }

    async fn auto_change(
        &self,
        requested: Option<Voters>,
    ) -> Result<Option<Messages>, ProposeError> {
        let _gate = self.format_gate.lock().await;
        let mut view = self.auto_leader_view().await?;
        if let Some(intent) = &view.pending {
            if requested
                .as_ref()
                .is_some_and(|target| *target != intent.new)
            {
                return Err(refused("another voter transition is pending"));
            }
        } else {
            let Some(new) = requested else {
                return Ok(None);
            };
            view.validate(&new)?;
            let old = &view.sets[0];
            if *old == new {
                return Ok(None);
            }
            self.formats_at_least(old.union(&new).copied(), ENTRY_VERSION)
                .await?;
            let replacement = if old.is_subset(&new) {
                None
            } else {
                let transfer = view
                    .transfer
                    .as_ref()
                    .filter(|t| {
                        new.len() == old.len()
                            && new.difference(old).count() == 1
                            && new
                                .difference(old)
                                .any(|id| view.nodes[id].addr == t.target)
                    })
                    .ok_or_else(|| refused("voter replacement requires a prepared Hub transfer"))?;
                Some(transfer.clone())
            };
            let intent = Intent {
                base: view.log,
                replacement,
                old: old.clone(),
                new,
                nodes: view.nodes.clone(),
            };
            let cmd = Command::DesiredSet {
                key: INTENT_KEY.into(),
                spec_json: serde_json::to_string(&intent).map_err(refused)?,
                expected: view.generation,
            };
            // DesiredSet is a format-1 CAS. It can use propose under the format gate.
            let (_, Response::Desired { generation }) = self.propose(cmd).await? else {
                return Err(refused("voter intent was not committed"));
            };
            view = self.auto_leader_view().await?;
            if view.generation != Some(generation) {
                return Err(refused("voter intent changed"));
            }
        }
        let intent = view
            .pending
            .as_ref()
            .ok_or_else(|| refused("missing voter intent"))?;
        self.formats_at_least(intent.old.union(&intent.new).copied(), ENTRY_VERSION)
            .await?;
        if view.sets.len() == 1 {
            #[cfg(test)]
            self.gate_paused(GateStep::VotersChecked).await;
            let sets = vec![intent.old.clone(), intent.new.clone()];
            self.auto_append(&view, sets, view.nodes.clone()).await?;
            view = self.auto_leader_view().await?;
        }
        view.messages(&self.lineage, "joint-v1").map(Some)
    }

    /// Called only on a currently authorized route from `leader_machine`. The local vote,
    /// log flush and snapshot must all cover this exact applied joint entry.
    pub async fn auto_ack_voters(
        &self,
        leader_machine: &str,
        challenge: &str,
    ) -> Result<String, ProposeError> {
        let view = self.auto_view().await?;
        let machine = &view
            .nodes
            .get(&self.id)
            .ok_or_else(|| refused("unbound voter"))?
            .addr;
        if view.nodes[&view.leader.node_id].addr != leader_machine
            || view
                .messages(&self.lineage, "joint-v1")?
                .get(machine)
                .map(String::as_str)
                != Some(challenge)
        {
            return Err(refused("unexpected joint challenge or leader"));
        }
        let covers = |id: Option<LogId>| id.is_some_and(|log| log.index() >= view.log.index());
        if !covers(
            self.raft
                .watch_log_progress()
                .get()
                .and_then(|flush| flush.last_log_id),
        ) && !covers(self.raft.watch_snapshot_progress().get())
        {
            return Err(refused("joint log not durable"));
        }
        if !covers(self.raft.watch_snapshot_progress().get()) {
            self.raft.trigger().snapshot().await.map_err(refused)?;
            self.raft
                .wait(Some(std::time::Duration::from_secs(10)))
                .metrics(
                    |m| covers(m.snapshot),
                    "persist applied joint configuration",
                )
                .await
                .map_err(refused)?;
        }
        let confirmed = self.auto_view().await?;
        if confirmed.log != view.log
            || confirmed.leader != view.leader
            || confirmed.generation != view.generation
        {
            return Err(refused("joint configuration changed during snapshot"));
        }
        confirmed
            .messages(&self.lineage, "durable-v1")?
            .remove(machine)
            .ok_or_else(|| refused("no incoming voter binding"))
    }

    /// Keys must come from fresh authenticated reply routes, never from the payload. The host
    /// rechecks authorization before this call and discards receipts on revocation.
    pub async fn auto_finish_voters(
        &self,
        receipts: BTreeMap<String, String>,
    ) -> Result<(), ProposeError> {
        let _gate = self.format_gate.lock().await;
        let view = self.auto_leader_view().await?;
        let intent = view.joint()?;
        if receipts != view.messages(&self.lineage, "durable-v1")? {
            return Err(refused("missing or mismatched joint acknowledgments"));
        }
        self.formats_at_least(intent.old.union(&intent.new).copied(), ENTRY_VERSION)
            .await?;
        self.auto_append(&view, vec![intent.new.clone()], view.nodes.clone())
            .await?;
        Ok(())
    }

    // Adding a learner through change_membership during a joint configuration can flatten
    // the joint entry. Use the same gate and conditional single append as voter changes.
    pub(super) async fn auto_add_learner(
        &self,
        id: NodeId,
        machine: &str,
    ) -> Result<(), ProposeError> {
        let gate = self.format_gate.lock().await;
        let view = self.auto_leader_view().await?;
        if view.pending.is_some()
            || machine.trim().is_empty()
            || machine.len() > MAX_METADATA_STRING_BYTES
            || self
                .read(|s| {
                    s.hub
                        .as_ref()
                        .is_some_and(|h| h.reservations.get(machine) != Some(&id))
                })
                .await
            || id == 0
            || view
                .nodes
                .iter()
                .any(|(node, n)| (*node == id) != (n.addr == machine))
        {
            return Err(refused(
                "learner conflicts with membership or pending voter change",
            ));
        }
        let mut nodes = view.nodes.clone();
        let appended = nodes.insert(id, BasicNode::new(machine)).is_none();
        let log = if appended {
            self.auto_append(&view, view.sets.clone(), nodes).await?
        } else {
            view.log
        };
        drop(gate);
        let result = self
            .raft
            .wait(Some(std::time::Duration::from_secs(20)))
            .metrics(
                |m| {
                    m.replication
                        .as_ref()
                        .and_then(|progress| progress.get(&id))
                        .copied()
                        .flatten()
                        .is_some_and(|matched| matched.index() >= log.index())
                },
                "auto learner reached membership",
            )
            .await;
        let Err(error) = result else { return Ok(()) };
        // WaitError's display includes a dump of membership and metrics.
        let cause = match error {
            openraft::metrics::WaitError::Timeout(..) => "learner replication timed out",
            openraft::metrics::WaitError::ShuttingDown => "control node shutting down",
        };
        // Only undo the admission this attempt appended. An existing learner
        // that is behind (for example after an election) is left to the
        // coordinator's sustained-evidence reconciliation.
        if !appended {
            return Err(refused(format!("existing learner not caught up: {cause}")));
        }
        let outcome = match self
            .auto_remove_learner(id, Some((view.leader, log, appended)), &|| true)
            .await
        {
            Ok(true) => "join rolled back".to_owned(),
            Ok(false) => "learner already absent".to_owned(),
            Err(why) => format!("join rollback refused: {why}"),
        };
        Err(refused(format!("{outcome}: {cause}")))
    }

    pub(super) async fn auto_remove_learner(
        &self,
        id: NodeId,
        rollback: Option<(Leader, LogId, bool)>,
        eligible: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, ProposeError> {
        // The gate serializes the final check with transfers, protected writes
        // and promotions. Never hold it across propose (Dirty takes it too).
        for _ in 0..3 {
            let gate = self.format_gate.lock().await;
            let view = self.auto_leader_view().await?;
            let Some(node) = view.nodes.get(&id) else {
                return Ok(false);
            };
            if view.sets.iter().any(|set| set.contains(&id)) || view.pending.is_some() {
                return Err(refused("voter or pending voter transition"));
            }
            let release = self.learner_release(&view, &node.addr).await?;
            if let Some((leader, log, appended)) = rollback {
                // Never undo a later admission, or one that caught up while
                // the timeout raced with a successful replication response.
                let metrics = self.raft.metrics();
                let current = metrics.borrow_watched();
                // A retry can be behind an unrelated membership change.
                // Missing leader metrics are not evidence of a failed join.
                let progress = current
                    .replication
                    .as_ref()
                    .and_then(|r| r.get(&id))
                    .ok_or_else(|| refused("learner progress unknown"))?;
                if view.leader != leader
                    || view.log != log
                    || progress.is_some_and(|matched| !appended || matched.index() >= log.index())
                {
                    return Err(refused("membership changed or learner caught up"));
                }
            }
            if !eligible() {
                return Err(refused("learner eligibility changed"));
            }
            if let Some(command) = release {
                drop(gate);
                match self.propose(command.into()).await?.1 {
                    Response::HubApplied { .. } => continue,
                    Response::HubRefused { reason } if reason == "revision conflict" => continue,
                    Response::HubRefused { reason } => return Err(refused(reason)),
                    _ => return Err(refused("Hub release not applied")),
                }
            }
            let mut nodes = view.nodes.clone();
            nodes.remove(&id);
            self.auto_append(&view, view.sets.clone(), nodes).await?;
            return Ok(true);
        }
        Err(refused("Hub revision changed during learner removal"))
    }

    // An empty replica set can only be reserved while the second node still
    // exists. A new revision fences acknowledgments for the old replica.
    async fn learner_release(
        &self,
        view: &View,
        machine: &str,
    ) -> Result<Option<HubCommand>, ProposeError> {
        self.read(|s| {
            let Some(hub) = &s.hub else { return Ok(None) };
            if hub.owner == machine
                || hub.transfer.as_ref().is_some_and(|t| t.target == machine)
                || hub.grant.as_ref().is_some_and(|g| g.machine == machine)
            {
                return Err(refused("learner is required by the Hub"));
            }
            if view.nodes.len() != 2
                || view.nodes[&self.id].addr != hub.owner
                || (hub.clean.is_none() && hub.dirty.as_ref().is_none_or(|d| d.replicas.is_empty()))
            {
                return Ok(None);
            }
            let lease = s
                .pool
                .brain_lease
                .as_ref()
                .filter(|l| {
                    l.holder_machine == hub.owner && l.live_at(s.clock_ms.max(self.now_ms()))
                })
                .ok_or_else(|| refused("last replica requires a live Hub owner lease"))?;
            // A roster CAS clears Clean without fabricating a pending
            // write. An existing Dirty must retain its operation and fence
            // old receipts before the two-node window closes.
            let Some(previous) = &hub.dirty else {
                return Ok(Some(HubCommand::Roster {
                    generation: hub.generation,
                    roster_revision: hub.roster_revision,
                    roster: hub.roster.clone(),
                }));
            };
            Ok(Some(HubCommand::Dirty {
                dirty: HubDirty {
                    generation: hub.generation,
                    previous_revision: hub.revision,
                    roster_revision: hub.roster_revision,
                    operation: previous.operation.clone(),
                    fence: lease.fence,
                    replicas: BTreeSet::new(),
                },
            }))
        })
        .await
    }

    async fn auto_append(
        &self,
        view: &View,
        sets: Vec<Voters>,
        nodes: Bindings,
    ) -> Result<LogId, ProposeError> {
        self.writable()?;
        let membership = Membership::new(sets, nodes).map_err(refused)?;
        let reply = self
            .raft
            .append_membership(
                membership,
                EntryPayload::Blank,
                [
                    Precondition::LastMembershipLogId {
                        last_membership_log_id: Some(view.log),
                    },
                    Precondition::CommittedLeaderId {
                        committed_leader_id: view.leader,
                    },
                ],
            )
            .await?;
        Ok(reply.log_id)
    }

    async fn auto_leader_view(&self) -> Result<View, ProposeError> {
        self.writable()?;
        let read = self
            .raft
            .ensure_linearizable(openraft::ReadPolicy::ReadIndex)
            .await
            .map_err(refused)?;
        let view = self.auto_view().await?;
        if view.leader.node_id != self.id || read.committed_leader_id() != &view.leader {
            return Err(refused("voter transition leadership changed"));
        }
        Ok(view)
    }

    async fn auto_view(&self) -> Result<View, ProposeError> {
        self.writable()?;
        if !self.lineage.is_auto() {
            return Err(refused("not an automatic fleet"));
        }
        let (_, applied): (_, StoredMembershipOf<TypeConfig>) =
            self.state.clone().applied_state().await.map_err(refused)?;
        let log = applied
            .log_id()
            .ok_or_else(|| refused("no applied membership"))?;
        let sets = applied.membership().get_joint_config().clone();
        let nodes: Bindings = applied.nodes().map(|(id, n)| (*id, n.clone())).collect();
        let (same, record, transfer) = self
            .read(|s| {
                (
                    s.lineage == self.lineage,
                    s.desired.get(INTENT_KEY).cloned(),
                    s.hub.as_ref().and_then(|h| h.transfer.clone()),
                )
            })
            .await;
        let m = self.raft.metrics().borrow_watched().clone();
        let leader = m.vote.leader_id;
        if !same
            || m.current_term != leader.term
            || !m.vote.committed
            || m.current_leader != Some(leader.node_id)
            || !applied.voter_ids().any(|id| id == leader.node_id)
            || *m.membership_config != applied
            || *m.committed_membership_config != applied
            || nodes
                .values()
                .map(|n| &n.addr)
                .collect::<BTreeSet<_>>()
                .len()
                != nodes.len()
        {
            return Err(refused("leadership or membership not confirmed"));
        }
        let mut view = View {
            leader,
            log,
            sets,
            nodes,
            generation: record.as_ref().map(|d| d.generation),
            pending: None,
            transfer,
        };
        let Some(record) = record else {
            return if view.sets.len() == 1 {
                Ok(view)
            } else {
                Err(refused("joint membership without a voter intent"))
            };
        };
        let intent: Intent = serde_json::from_str(&record.spec_json).map_err(refused)?;
        if record.generation <= intent.base.index() {
            return Err(refused("voter intent predates its base"));
        }
        let cancelled = intent.replacement.is_some() && intent.replacement != view.transfer;
        match view.sets.as_slice() {
            // Completed and aborted operations stay terminal even if more learners join.
            [current] if *current == intent.new && log.index() > record.generation => {
                return Ok(view);
            }
            [current] if *current == intent.old && cancelled => return Ok(view),
            [current] if *current == intent.old && log == intent.base => {}
            [old, new]
                if *old == intent.old
                    && *new == intent.new
                    && log.index() > record.generation
                    && !cancelled => {}
            _ => return Err(refused("membership does not match voter intent")),
        }
        if view.nodes != intent.nodes {
            return Err(refused("voter bindings changed during transition"));
        }
        view.validate(&intent.new)?;
        view.pending = Some(intent);
        Ok(view)
    }
}
