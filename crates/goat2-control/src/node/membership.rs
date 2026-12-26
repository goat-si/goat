use super::*;

mod auto;
mod auto_view;
pub use auto_view::{VOTER_STANDBY_KEY, encode_voter_standby_machines, voter_standby_machines};

impl ControlNode {
    /// "Make this machine the new Home" (PRD home.md, person-confirmed, only when the old record
    /// cannot recover): starts `node.lineage` (`old lineage.next(unique id)`) as a record of this
    /// one voter, from `old` (the old state machine's state, applied up to log index
    /// `old_applied`), in its own empty control folder (`log` and `state` opened there).
    ///
    /// Crash-safe in order: the seeded state is made durable first (a snapshot file), then the
    /// record is initialized, then Home is set; calling it again on the same folder after a crash
    /// finishes the job. The host publishes the new lineage by writing `cluster.json` (lineage and
    /// folder) only after this returns, so a crash before that leaves the old record in charge and
    /// the half-made folder is discarded or retried. Old members refuse the new lineage and learn
    /// they are superseded; others join back with [`Self::add_learner`] and [`Self::set_voters`].
    /// The host serves peers on the new lineage only after `cluster.json` is written: an old
    /// member that reached a half-made record would mark itself superseded by a lineage that a
    /// crash then discards.
    #[allow(clippy::too_many_arguments)] // reason: inputs define the public recovery operation
    pub async fn start_new_home<T: ControlTransport, L: RaftLogStorage<TypeConfig>>(
        node: NodeConfig,
        machine: &str,
        old: ControlState,
        old_applied: u64,
        transport: Arc<T>,
        log: L,
        state: StateMachineStore,
        clock: Clock,
    ) -> Result<Self, NewHomeError> {
        let lineage = node.lineage.clone();
        // A retry finds its own seed; a blank folder gets one; a folder holding another lineage's
        // record (one folder per lineage, see above) is refused instead of seeded over.
        let (own, blank_state) = state
            .read(|s| (s.lineage == lineage, *s == ControlState::default()))
            .await;
        // A record that never snapshotted has a blank state machine until its log is replayed:
        // blank also means no log and no vote.
        let mut log = log;
        let failed = |e: std::io::Error| NewHomeError(e.to_string());
        let blank = blank_state
            && log
                .get_log_state()
                .await
                .map_err(failed)?
                .last_log_id
                .is_none()
            && openraft::storage::RaftLogReader::read_vote(&mut log.get_log_reader().await)
                .await
                .map_err(failed)?
                .is_none();
        if !own && !blank {
            return Err(NewHomeError(format!(
                "this control folder holds another record; start lineage {lineage:?} on an empty one"
            )));
        }
        if !own {
            state
                .seed_durable(old.into_new_lineage(old_applied, lineage))
                .await
                .map_err(|e| NewHomeError(e.to_string()))?;
        }
        let me = Self::start(node, transport, log, state, clock)
            .await
            .map_err(|e| NewHomeError(e.to_string()))?;
        if !me
            .raft
            .is_initialized()
            .await
            .map_err(|e| NewHomeError(e.to_string()))?
        {
            let voters = BTreeMap::from([(me.id, BasicNode::new(machine))]);
            me.raft
                .initialize(voters)
                .await
                .map_err(|e| NewHomeError(e.to_string()))?;
        }
        let home = Command::SetHome {
            machine: machine.to_owned(),
        };
        let limit = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        let home_index = loop {
            match me.propose(home.clone()).await {
                Ok((index, _)) => break index,
                Err(e) if tokio::time::Instant::now() > limit => {
                    return Err(NewHomeError(e.to_string()));
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
            }
        };
        me.seal_seed(home_index)
            .await
            .map_err(|e| NewHomeError(e.to_string()))?;
        Ok(me)
    }

    /// A new lineage's carried state exists only in its state machine: a member joining on an
    /// empty folder would replay the log from index 1 onto a blank state (lineage 1, none of the
    /// carried leases, placements or receipts) and compute other tokens than the leader. So
    /// before anyone joins, the state goes into a snapshot and the log behind it is purged:
    /// openraft then has to send the snapshot, and with it the lineage and carried state.
    ///
    /// `applied_at_least`: the log index the seal must cover (SetHome's from `start_new_home`).
    /// openraft's metrics can lag an entry that was already applied and answered, most on a busy
    /// machine, so this waits for them instead of reading them once.
    async fn seal_seed(&self, applied_at_least: u64) -> Result<(), ProposeError> {
        if self.lineage.n <= 1 {
            return Ok(());
        }
        let failed = |e: &dyn std::fmt::Display| ProposeError::SeedNotSealed(e.to_string());
        let limit = Some(std::time::Duration::from_secs(30));
        let m = self
            .raft
            .wait(limit)
            .metrics(
                |m| {
                    m.purged.is_some()
                        || m.last_applied
                            .is_some_and(|l| l.index() >= applied_at_least)
                },
                "applied before sealing",
            )
            .await
            .map_err(|e| failed(&e))?;
        if m.purged.is_some() {
            return Ok(());
        }
        let applied = m.last_applied.ok_or_else(|| {
            ProposeError::SeedNotSealed("applied index missing after wait".to_owned())
        })?;
        self.raft
            .trigger()
            .snapshot()
            .await
            .map_err(|e| failed(&e))?;
        self.raft
            .wait(limit)
            .metrics(
                |m| m.snapshot.is_some_and(|s| s.index() >= applied.index()),
                "seed snapshot",
            )
            .await
            .map_err(|e| failed(&e))?;
        self.raft
            .trigger()
            .purge_log(applied.index())
            .await
            .map_err(|e| failed(&e))?;
        self.raft
            .wait(limit)
            .metrics(|m| m.purged.is_some(), "log purged behind the seed")
            .await
            .map_err(|e| failed(&e))?;
        Ok(())
    }

    /// Adds a machine as a learner (it receives the log; it does not vote yet). On a new
    /// lineage it first makes sure the carried state reaches it as a snapshot (see `seal_seed`).
    pub async fn add_learner(&self, id: NodeId, machine: &str) -> Result<(), ProposeError> {
        self.writable()?;
        self.seal_seed(0).await?;
        // A record formed by this machine alone: admitting the first other machine makes it the
        // Pool's founder (kept if already recorded). Records formed by several voters have none,
        // and so do records whose machine runs with the Pool off.
        if self.pool_enabled() {
            self.mark_founder_if_alone().await?;
        }
        if self.lineage.is_auto() {
            return self.auto_add_learner(id, machine).await;
        }
        self.raft
            .add_learner(id, BasicNode::new(machine), true)
            .await
            .map(|_| ())
            .map_err(ProposeError::from)
    }

    /// Forget a learner without changing any voting configuration. Automatic
    /// records also have to retire the last replica's protected revision.
    pub async fn remove_learner(&self, id: NodeId) -> Result<bool, ProposeError> {
        self.remove_learner_if(id, || true).await
    }

    /// Recheck the coordinator's evidence under the membership gate, including
    /// after releasing a protected revision. The check must be nonblocking.
    pub async fn remove_learner_if(
        &self,
        id: NodeId,
        eligible: impl Fn() -> bool + Sync,
    ) -> Result<bool, ProposeError> {
        self.writable()?;
        if id == self.id {
            return Err(ProposeError::NotConfirmed("cannot remove self".into()));
        }
        if self.lineage.is_auto() {
            return self.auto_remove_learner(id, None, &eligible).await;
        }
        let _gate = self.format_gate.lock().await;
        use openraft::storage::RaftStateMachine;
        use openraft::{EntryPayload, Membership, Precondition};
        let read = self
            .raft
            .ensure_linearizable(openraft::ReadPolicy::ReadIndex)
            .await
            .map_err(|e| ProposeError::NotConfirmed(e.to_string()))?;
        let (_, membership) = self
            .state
            .clone()
            .applied_state()
            .await
            .map_err(|e| ProposeError::NotConfirmed(e.to_string()))?;
        let sets = membership.membership().get_joint_config();
        if sets.len() != 1 {
            return Err(ProposeError::NotConfirmed("joint membership".into()));
        }
        if membership.voter_ids().any(|v| v == id) {
            return Err(ProposeError::NotConfirmed("cannot remove a voter".into()));
        }
        if membership.membership().get_node(&id).is_none() {
            return Ok(false);
        }
        if !eligible() {
            return Err(ProposeError::NotConfirmed(
                "learner eligibility changed".into(),
            ));
        }
        // RemoveNodes can flatten a joint configuration. Append exactly the
        // checked voter set and fail if leadership or membership moved.
        let nodes = membership
            .nodes()
            .filter(|(key, _)| **key != id)
            .map(|(key, node)| (*key, node.clone()))
            .collect::<BTreeMap<_, _>>();
        let next = Membership::new(sets.clone(), nodes)
            .map_err(|e| ProposeError::NotConfirmed(e.to_string()))?;
        self.raft
            .append_membership(
                next,
                EntryPayload::Blank,
                [
                    Precondition::LastMembershipLogId {
                        last_membership_log_id: *membership.log_id(),
                    },
                    Precondition::CommittedLeaderId {
                        committed_leader_id: *read.committed_leader_id(),
                    },
                ],
            )
            .await?;
        Ok(true)
    }

    /// Makes exactly these nodes the voters (each must already be a learner or voter); others
    /// stay as learners. Refuses an even count (PRD home.md: 1, 3 or 5 voters, never 2); which
    /// machines vote is the host's choice (always-on, direct paths first).
    pub async fn set_voters(
        &self,
        voters: std::collections::BTreeSet<NodeId>,
    ) -> Result<(), ProposeError> {
        self.writable()?;
        if self.lineage.is_auto() {
            return Err(ProposeError::NotConfirmed(
                "automatic records require joint voter acknowledgments".into(),
            ));
        }
        if voters.len().is_multiple_of(2) {
            return Err(ProposeError::VoterCount(voters.len()));
        }
        // Once the record holds Pool state, a voter that cannot apply Pool entries would read a
        // different record (and, as leader, accept a second main): it may not vote. Checked under
        // the format gate, after every entry an earlier leader committed is applied here, so a
        // Pool entry cannot land between the check and the change.
        let _gate = self.format_gate.lock().await;
        if self.raft.metrics().borrow_watched().state == ServerState::Leader {
            self.raft
                .ensure_linearizable(openraft::ReadPolicy::ReadIndex)
                .await
                .map_err(|e| ProposeError::NotConfirmed(e.to_string()))?;
        }
        let pool_version = self.state.read(|s| s.pool_entry_version()).await;
        if pool_version > 1 {
            self.formats_at_least(voters.iter().copied(), pool_version)
                .await?;
        }
        #[cfg(test)]
        self.gate_paused(GateStep::VotersChecked).await;
        self.raft
            .change_membership(ChangeMembers::ReplaceAllVoters(voters), true)
            .await
            .map(|_| ())
            .map_err(ProposeError::from)
    }

    /// Records in the record that this node applies entry format [`ENTRY_VERSION`] (through the
    /// leader). The host calls it before it writes a newer-format entry; repeating it is free.
    pub async fn record_entry_format(&self) -> Result<(), ProposeError> {
        let key = entry_format_key(self.id);
        let want = ENTRY_VERSION.to_string();
        for _ in 0..3 {
            let current = self
                .state
                .read(|s| {
                    (
                        s.entry_format_of(self.id),
                        s.desired.get(&key).map(|d| d.generation),
                    )
                })
                .await;
            if current.0 >= ENTRY_VERSION {
                return self.mark_founder_if_alone().await;
            }
            let cmd = Command::DesiredSet {
                key: key.clone(),
                spec_json: want.clone(),
                expected: current.1,
            };
            match self.propose_or_forward(cmd).await? {
                (_, Response::Desired { .. }) => return self.mark_founder_if_alone().await,
                // Written by an earlier try this replica has not applied yet: read again.
                (index, Response::DesiredConflict { .. }) => self.wait_applied(index).await,
                (_, _) => {
                    return Err(ProposeError::FormatNotReady {
                        node: self.id,
                        version: ENTRY_VERSION,
                    });
                }
            }
        }
        Ok(())
    }

    /// The record's only voter, with no learner, is the Pool's founder: recorded before anyone
    /// can join.
    async fn mark_founder_if_alone(&self) -> Result<(), ProposeError> {
        let membership = self
            .raft
            .metrics()
            .borrow_watched()
            .membership_config
            .membership()
            .clone();
        let alone = membership.voter_ids().eq([self.id])
            && membership.non_write_voter_ids().next().is_none();
        if alone {
            self.mark_founder().await
        } else {
            Ok(())
        }
    }

    /// Records this node as the Pool's founder unless one is recorded (format-1 compare-and-set).
    async fn mark_founder(&self) -> Result<(), ProposeError> {
        if self.state.read(|s| s.pool_founder().is_some()).await {
            return Ok(());
        }
        let cmd = Command::DesiredSet {
            key: POOL_FOUNDER_KEY.to_owned(),
            spec_json: self.id.to_string(),
            expected: None,
        };
        // A new leader takes a moment to start its term: retry that briefly.
        let limit = std::time::Duration::from_millis(3 * self.raft.config().election_timeout_max);
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            match self.propose_or_forward(cmd.clone()).await {
                Ok(_) => return Ok(()),
                Err(e) if tokio::time::Instant::now() >= deadline => return Err(e),
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
            }
        }
    }

    /// Tests: stops here while holding the gate if a test asked for this step.
    #[cfg(test)]
    pub(super) async fn gate_paused(&self, step: GateStep) {
        let pause = {
            let mut slot = self.gate_pause.lock().expect("gate pause");
            match slot.as_ref() {
                Some(p) if p.step == step => slot.take(),
                _ => None,
            }
        };
        if let Some(p) = pause {
            p.reached.notify_one();
            p.resume.notified().await;
        }
    }

    /// Waits (bounded) until this replica applied log index `index`.
    async fn wait_applied(&self, index: u64) {
        let _ = self
            .raft
            .wait(Some(std::time::Duration::from_secs(5)))
            .metrics(
                |m| m.last_applied.is_some_and(|l| l.index() >= index),
                "entry format applied",
            )
            .await;
    }

    /// Every one of `nodes` has recorded entry format `version` in this replica.
    pub(super) async fn formats_at_least(
        &self,
        nodes: impl IntoIterator<Item = NodeId>,
        version: u16,
    ) -> Result<(), ProposeError> {
        let nodes: Vec<NodeId> = nodes.into_iter().collect();
        let behind = self
            .state
            .read(|s| {
                nodes
                    .iter()
                    .copied()
                    .find(|n| s.entry_format_of(*n) < version)
            })
            .await;
        match behind {
            Some(node) => Err(ProposeError::FormatNotReady { node, version }),
            None => Ok(()),
        }
    }

    /// A newer-format entry is written only while every voter has recorded that format: a voter
    /// that skipped it would hold another record. While the voters change, only an automatic
    /// record's `during_change` entries are written, and only if the voters of both sets recorded
    /// it. The change stays open until every new voter answered, and an owner that cannot renew its
    /// lease until then has to refuse every message to its bots.
    pub(super) async fn format_ready(
        &self,
        version: u16,
        during_change: bool,
    ) -> Result<(), ProposeError> {
        let membership = self
            .raft
            .metrics()
            .borrow_watched()
            .membership_config
            .membership()
            .clone();
        if membership.get_joint_config().len() > 1 && !(during_change && self.lineage.is_auto()) {
            return Err(ProposeError::VotersChanging { version });
        }
        // Of both sets while they change.
        let voters: Vec<NodeId> = membership.voter_ids().collect();
        self.formats_at_least(voters, version).await
    }
}

#[cfg(test)]
mod explicit_tests;
#[cfg(test)]
mod tests;
