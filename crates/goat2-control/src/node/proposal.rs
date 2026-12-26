use super::*;

/// The entries an owner needs to keep answering, which say nothing about who votes. A Hub move is
/// what a voter change can be for, so its entries wait for the change to end.
fn during_voter_change(cmd: &Command) -> bool {
    use crate::state::HubCommand;
    match cmd {
        Command::PoolBrainAcquire { .. } | Command::PoolBrainCheck { .. } => true,
        Command::Hub { command } => matches!(
            **command,
            HubCommand::Dirty { .. } | HubCommand::Clean { .. }
        ),
        _ => false,
    }
}

impl ControlNode {
    /// Proposes one command through the leader; returns the entry's log index and the state
    /// machine's answer. Tokens (fences, attempts, firings, generations) are in the answer: after
    /// a new Home they differ from the log index (`ControlState::token`). On a new leader it first waits (up to
    /// `election_max_ms`) for that term's TermStart, so lease grace always starts from it.
    pub async fn propose(&self, cmd: Command) -> Result<(u64, Response), ProposeError> {
        self.propose_from(self.lineage.clone(), cmd).await
    }

    /// [`Self::propose`] for a command naming tokens of lineage `origin`: the host keeps each
    /// token with the lineage that issued it ([`Self::lineage`] of the node it came from) and
    /// passes it here, so a token from a superseded record is refused
    /// ([`Response::OtherLineage`]) instead of matching an equal token of this one.
    pub async fn propose_from(
        &self,
        origin: LineageId,
        cmd: Command,
    ) -> Result<(u64, Response), ProposeError> {
        self.writable()?;
        // Pre-commit size validation: reject oversized inline payloads and oversized serialized
        // entries BEFORE appending anything to the Raft log.
        match &cmd {
            Command::PlacementResolve { payload_json, .. }
                if payload_json.len() > MAX_INLINE_PAYLOAD_BYTES =>
            {
                return Err(ProposeError::EntryTooLarge {
                    max_bytes: MAX_INLINE_PAYLOAD_BYTES,
                    actual_bytes: payload_json.len(),
                });
            }
            Command::DesiredSet { spec_json, .. } if spec_json.len() > MAX_INLINE_PAYLOAD_BYTES => {
                return Err(ProposeError::EntryTooLarge {
                    max_bytes: MAX_INLINE_PAYLOAD_BYTES,
                    actual_bytes: spec_json.len(),
                });
            }
            Command::PlacementStarted {
                thread_id, run_id, ..
            } => {
                if thread_id.len() > MAX_METADATA_STRING_BYTES {
                    return Err(ProposeError::EntryTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: thread_id.len(),
                    });
                }
                if let Some(rid) = run_id
                    && rid.len() > MAX_METADATA_STRING_BYTES
                {
                    return Err(ProposeError::EntryTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: rid.len(),
                    });
                }
            }
            Command::PlacementNotStarted {
                thread_id: Some(tid),
                ..
            } if tid.len() > MAX_METADATA_STRING_BYTES => {
                return Err(ProposeError::EntryTooLarge {
                    max_bytes: MAX_METADATA_STRING_BYTES,
                    actual_bytes: tid.len(),
                });
            }
            Command::PlacementRunAgain { decided_by, .. }
                if decided_by.len() > MAX_METADATA_STRING_BYTES =>
            {
                return Err(ProposeError::EntryTooLarge {
                    max_bytes: MAX_METADATA_STRING_BYTES,
                    actual_bytes: decided_by.len(),
                });
            }
            Command::PoolMainClaim {
                bot_id, machine, ..
            } => {
                pool_fields_fit(&[bot_id, machine])?;
            }
            Command::PoolMemberImport {
                machine,
                machine_label,
                bot_id,
                name,
            } => {
                pool_fields_fit(&[machine, machine_label, bot_id, name])?;
            }
            Command::PoolBrainAcquire { machine, .. }
            | Command::PoolBrainCheck { machine, .. }
            | Command::PoolPrimarySet {
                machine: Some(machine),
            } => {
                pool_fields_fit(&[machine])?;
            }
            _ => {}
        }
        // A newer-format entry is checked and written under the format gate (see set_voters).
        let version = cmd.entry_version();
        let _gate = if version > 1 {
            let gate = self.format_gate.lock().await;
            self.format_ready(version, during_voter_change(&cmd))
                .await?;
            #[cfg(test)]
            self.gate_paused(GateStep::EntryChecked).await;
            Some(gate)
        } else {
            None
        };
        let entry = ControlEntry::new((self.clock)(), &cmd).from_lineage(origin);
        let entry_bytes = serde_json::to_vec(&entry).map_or(usize::MAX, |b| b.len());
        if entry_bytes > MAX_ENTRY_BYTES {
            return Err(ProposeError::EntryTooLarge {
                max_bytes: MAX_ENTRY_BYTES,
                actual_bytes: entry_bytes,
            });
        }

        let m = self.raft.metrics().borrow_watched().clone();
        if m.state == ServerState::Leader {
            let term = m.current_term;
            let mut started = self.term_started.clone();
            let limit = std::time::Duration::from_millis(self.raft.config().election_timeout_max);
            let ready = tokio::time::timeout(limit, started.wait_for(|t| *t >= term)).await;
            if !matches!(ready, Ok(Ok(_))) {
                // Nothing may commit ahead of this term TermStart: retry soon (as a leader whose
                // quorum lease lapsed answers, openraft docs/protocol/check_quorum.md).
                let retry = ForwardToLeader::empty();
                return Err(RaftError::APIError(ClientWriteError::ForwardToLeader(retry)).into());
            }
        }
        let reply = self.raft.client_write(entry).await?;
        Ok((reply.log_id.index(), reply.data))
    }

    /// Whether `fence` is still the live token of lease `key` held by `holder`: commits a
    /// [`Command::FenceCheck`] through the leader and answers from its applied result, at that
    /// entry's time. Call it right before a hard-to-undo action; on a follower or a cut-off leader
    /// it fails (within `election_max_ms`) instead of answering from a stale copy. Once it has said
    /// "expired", no failover makes the lease live again; only its own holder renewing it with the
    /// same token can, while nobody else has taken it (see `ControlState` lease renewal).
    pub async fn check_fence(
        &self,
        key: &str,
        holder: &str,
        fence: u64,
    ) -> Result<bool, FenceCheckError> {
        let limit = std::time::Duration::from_millis(self.raft.config().election_timeout_max);
        let cmd = Command::FenceCheck {
            key: key.to_owned(),
            fence,
            holder: Some(holder.to_owned()),
        };
        match tokio::time::timeout(limit, self.propose(cmd)).await {
            Err(_) => Err(FenceCheckError::Unconfirmed),
            Ok(Err(e)) => Err(FenceCheckError::Refused(e)),
            Ok(Ok((_, Response::Fence { live }))) => Ok(live),
            Ok(Ok((_, other))) => Err(FenceCheckError::Unexpected(other)),
        }
    }

    /// Whether `fence` is still `machine`'s live brain lease with at least `margin_ms` left
    /// (goat2-control `state::pool_brain`): commits a [`Command::PoolBrainCheck`] through the
    /// leader (forwarded from a follower or learner) and answers from its applied result. Call it
    /// right before the main bot replies or dispatches. Fail closed: when no quorum commits the
    /// check within `election_max_ms` (a sleeping machine that just woke, a cut-off leader, a
    /// split mesh), or the record answers anything else, this is an error and nothing may go out.
    /// A check that found the fence expired or replaced stays so: the next grant is a new fence.
    pub async fn check_brain_fence(
        &self,
        machine: &str,
        fence: u64,
        margin_ms: u64,
    ) -> Result<BrainFence, FenceCheckError> {
        let limit = std::time::Duration::from_millis(self.raft.config().election_timeout_max);
        let cmd = Command::PoolBrainCheck {
            machine: machine.to_owned(),
            fence,
            margin_ms,
            wall_ms: self.now_ms(),
        };
        match tokio::time::timeout(limit, self.propose_or_forward(cmd)).await {
            Err(_) => Err(FenceCheckError::Unconfirmed),
            Ok(Err(e)) => Err(FenceCheckError::Refused(e)),
            Ok(Ok((
                _,
                Response::PoolBrainFence {
                    live,
                    lease,
                    checked_at_ms,
                },
            ))) => Ok(BrainFence {
                live,
                lease,
                checked_at_ms,
            }),
            Ok(Ok((_, other))) => Err(FenceCheckError::Unexpected(other)),
        }
    }

    /// Proposes `cmd` locally when this node is leader, or forwards it via [`RaftRpc::ControlPropose`]
    /// to the current leader (following bounded redirects) when this node is a follower or learner.
    pub async fn propose_or_forward(&self, cmd: Command) -> Result<(u64, Response), ProposeError> {
        self.propose_from_or_forward(self.lineage.clone(), cmd)
            .await
    }

    /// Like [`Self::propose_or_forward`], explicitly naming the token `origin` lineage.
    pub async fn propose_from_or_forward(
        &self,
        origin: LineageId,
        cmd: Command,
    ) -> Result<(u64, Response), ProposeError> {
        self.writable()?;
        match self.propose_from(origin.clone(), cmd.clone()).await {
            Ok(committed) => Ok(committed),
            Err(ProposeError::Raft(RaftError::APIError(ClientWriteError::ForwardToLeader(
                fwd,
            )))) => {
                let (leader_id, leader_addr) = match (fwd.leader_id, fwd.leader_node) {
                    (Some(id), Some(node)) => (id, node.addr),
                    _ => self
                        .current_leader_endpoint()
                        .ok_or(ForwardError::NoLeader { peer: self.id })?,
                };
                if leader_id == self.id {
                    return Err(ForwardError::NoLeader { peer: self.id }.into());
                }
                // The leader appends what it is sent: never a format it has not recorded.
                let version = cmd.entry_version();
                if version > 1 {
                    self.formats_at_least([leader_id], version).await?;
                }
                transport::forward_propose_via(
                    self.transport.as_ref(),
                    self.id,
                    &self.lineage,
                    Some(&self.superseded),
                    leader_id,
                    &leader_addr,
                    origin,
                    cmd,
                )
                .await
                .map_err(ProposeError::from)
            }
            Err(other) => Err(other),
        }
    }

    /// Forwards a command starting at `peer_id` / `peer_addr`, following bounded leader redirects.
    pub async fn propose_via_peer(
        &self,
        peer_id: NodeId,
        peer_addr: &str,
        cmd: Command,
    ) -> Result<(u64, Response), ForwardError> {
        transport::forward_propose_via(
            self.transport.as_ref(),
            self.id,
            &self.lineage,
            Some(&self.superseded),
            peer_id,
            peer_addr,
            self.lineage.clone(),
            cmd,
        )
        .await
    }

    /// Watches control state changes from `peer_id` / `peer_addr`, decoding a bounded compressed
    /// snapshot only when the peer's applied index exceeds `since_index`.
    pub async fn watch_from_peer(
        &self,
        peer_id: NodeId,
        peer_addr: &str,
        since_index: u64,
    ) -> Result<WatchUpdate, WatchError> {
        transport::watch_peer_via(
            self.transport.as_ref(),
            self.id,
            &self.lineage,
            Some(&self.superseded),
            peer_id,
            peer_addr,
            since_index,
        )
        .await
    }

    fn current_leader_endpoint(&self) -> Option<(NodeId, String)> {
        let m = self.raft.metrics().borrow_watched().clone();
        let leader_id = m.current_leader?;
        let leader_addr = m
            .membership_config
            .membership()
            .get_node(&leader_id)
            .map(|n| n.addr.clone())?;
        Some((leader_id, leader_addr))
    }

    async fn is_authorized(&self, from: NodeId, access: ControlAccess) -> bool {
        let m = self.raft.metrics().borrow_watched().clone();
        if self.lineage.is_auto() {
            let Some(node) = m.membership_config.membership().get_node(&from) else {
                return false;
            };
            return from != self.id && self.state.applied_member(from, &node.addr).await;
        }
        if m.membership_config
            .membership()
            .nodes()
            .any(|(id, _)| *id == from)
        {
            return true;
        }
        self.authorizer
            .as_ref()
            .is_some_and(|auth| auth(from, access))
    }

    // The host authenticates request.sender() against the live route. Only the effective
    // voters may send consensus RPCs, including both halves of a joint configuration.
    fn auto_raft_sender(&self, request: &RaftRequest) -> bool {
        let from = request.sender();
        let m = self.raft.metrics().borrow_watched().clone();
        let membership = m.membership_config.membership();
        if from == self.id || from == 0 {
            return false;
        }
        if membership.voter_ids().any(|id| id == from) {
            return true;
        }
        membership.nodes().next().is_none()
            && matches!(
                request.rpc,
                RaftRpc::Append(_) | RaftRpc::Snapshot { .. } | RaftRpc::SnapshotChunk { .. }
            )
            && self
                .authorizer
                .as_ref()
                .is_some_and(|auth| auth(from, ControlAccess::BootstrapReplication))
    }

    fn auto_forward_allowed(&self, from: NodeId, cmd: &Command) -> bool {
        let m = self.raft.metrics().borrow_watched().clone();
        let membership = m.membership_config.membership();
        let Some(peer) = membership.get_node(&from) else {
            return false;
        };
        let own = |machine: &str| peer.addr == machine;
        match cmd {
            Command::DesiredSet {
                key,
                spec_json,
                expected,
            } => {
                (key == &entry_format_key(from) && spec_json == &ENTRY_VERSION.to_string())
                    || (expected.is_none()
                        && spec_json == "1"
                        && (key == &crate::state::pool_no_main_key(from)
                            || key == &crate::state::pool_worker_key(&peer.addr)))
            }
            Command::PoolMainClaim { machine, node, .. } => *node == from && own(machine),
            Command::PoolBrainAcquire { machine, node, .. } => {
                *node == from && own(machine) && membership.voter_ids().any(|id| id == from)
            }
            // Only a current owner voter may reserve its own pending copy
            // over Raft when Fleet Hub RPC is down. Never forward Clean or
            // a transfer. Apply checks membership, revision and lease again.
            Command::Hub { command } => {
                let crate::state::HubCommand::Dirty { dirty } = command.as_ref() else {
                    return false;
                };
                membership.voter_ids().any(|id| id == from)
                    && membership.nodes().count() >= 3
                    && !dirty.replicas.is_empty()
                    && self.read_applied(|s| {
                        s.hub.as_ref().is_some_and(|h| {
                            h.ready()
                                && own(&h.owner)
                                && h.reservations.get(&h.owner) == Some(&from)
                                && h.generation == dirty.generation
                                && h.roster_revision == dirty.roster_revision
                                && s.pool.brain_lease.as_ref().is_some_and(|lease| {
                                    lease.holder_machine == h.owner
                                        && lease.fence == dirty.fence
                                        && lease.live_at(s.clock_ms.max(self.now_ms()))
                                })
                        })
                    })
            }
            // A receiver checks the *sender's* lease before acting on its
            // fenced command. This operation can neither grant nor renew it.
            Command::PoolBrainCheck { machine, .. } => {
                self.read_applied(|s| s.hub.as_ref().is_some_and(|h| h.owner == *machine))
            }
            _ => false,
        }
    }

    /// A request from a peer, as delivered by the transport. Only manual records can be
    /// superseded by learning a newer lineage over Raft.
    pub async fn handle(&self, request: RaftRequest) -> RaftResponse {
        if request.lineage != self.lineage {
            if !self.lineage.is_auto() && request.lineage > self.lineage {
                mark_superseded(&self.superseded, &request.lineage);
            }
            return RaftResponse::OtherLineage {
                current: self.lineage.clone(),
            };
        }
        if self.lineage.is_auto()
            && !matches!(
                request.rpc,
                RaftRpc::ControlPropose { .. } | RaftRpc::ControlWatch { .. }
            )
            && !self.auto_raft_sender(&request)
        {
            return RaftResponse::Unauthorized;
        }
        let reply = match request.rpc {
            RaftRpc::ControlPropose { from, origin, cmd } => {
                RaftReply::ControlPropose(self.handle_control_propose(from, origin, cmd).await)
            }
            RaftRpc::ControlWatch { from, since_index } => {
                RaftReply::ControlWatch(self.handle_control_watch(from, since_index).await)
            }
            rpc => {
                transport::serve_bound(&self.raft, &self.snapshots, rpc, Some(&self.lineage)).await
            }
        };
        RaftResponse::Reply(reply)
    }

    async fn handle_control_propose(
        &self,
        from: NodeId,
        origin: LineageId,
        cmd: Command,
    ) -> ControlProposeReply {
        if !self.is_authorized(from, ControlAccess::Propose).await
            || (self.lineage.is_auto()
                && (origin != self.lineage || !self.auto_forward_allowed(from, &cmd)))
        {
            return ControlProposeReply::Rejected {
                reason: "unauthorized".to_owned(),
            };
        }
        if let Err(err) = self.writable() {
            return ControlProposeReply::Rejected {
                reason: err.to_string(),
            };
        }
        let m = self.raft.metrics().borrow_watched().clone();
        if m.state != ServerState::Leader {
            let leader_id = m.current_leader;
            let leader_addr = leader_id.and_then(|id| {
                m.membership_config
                    .membership()
                    .get_node(&id)
                    .map(|n| n.addr.clone())
            });
            return ControlProposeReply::ForwardToLeader {
                leader_id,
                leader_addr,
            };
        }
        match self.propose_from(origin, cmd).await {
            Ok((index, response)) => ControlProposeReply::Committed { index, response },
            Err(ProposeError::Raft(RaftError::APIError(ClientWriteError::ForwardToLeader(
                fwd,
            )))) => ControlProposeReply::ForwardToLeader {
                leader_id: fwd.leader_id,
                leader_addr: fwd.leader_node.map(|n| n.addr),
            },
            Err(err) => ControlProposeReply::Rejected {
                reason: err.to_string(),
            },
        }
    }

    async fn handle_control_watch(&self, from: NodeId, since_index: u64) -> ControlWatchReply {
        if !self.is_authorized(from, ControlAccess::Watch).await {
            return ControlWatchReply {
                applied_index: 0,
                leader_id: None,
                leader_addr: None,
                snapshot: None,
                error: Some("unauthorized".to_owned()),
            };
        }
        let m = self.raft.metrics().borrow_watched().clone();
        let leader_id = m.current_leader;
        let leader_addr = leader_id.and_then(|id| {
            m.membership_config
                .membership()
                .get_node(&id)
                .map(|n| n.addr.clone())
        });
        match self.state.snapshot_since(since_index).await {
            Ok((applied_index, snapshot)) => ControlWatchReply {
                applied_index,
                leader_id,
                leader_addr,
                snapshot,
                error: None,
            },
            Err(err) => ControlWatchReply {
                applied_index: m.last_applied.map_or(0, |id| id.index()),
                leader_id,
                leader_addr,
                snapshot: None,
                error: Some(err.to_string()),
            },
        }
    }
}

/// Pre-commit cap on the Pool commands' ids and names (as the placement metadata fields).
fn pool_fields_fit(fields: &[&String]) -> Result<(), ProposeError> {
    match fields.iter().map(|f| f.len()).max() {
        Some(actual_bytes) if actual_bytes > MAX_METADATA_STRING_BYTES => {
            Err(ProposeError::EntryTooLarge {
                max_bytes: MAX_METADATA_STRING_BYTES,
                actual_bytes,
            })
        }
        _ => Ok(()),
    }
}
