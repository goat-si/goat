//! One machine's control-record node: openraft wired to the stores, the transport and the
//! timings, with the leader's clock stamped on every proposal.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use openraft::async_runtime::WatchReceiver;
use openraft::errors::{ClientWriteError, Fatal, ForwardToLeader, InitializeError, RaftError};
use openraft::storage::RaftLogStorage;
use openraft::{BasicNode, Config, ServerState};

use crate::state::{Command, ControlEntry, ControlState, Response};
use crate::store::StateMachineStore;
use crate::transport::{self, ControlNetworkFactory, ControlTransport, RaftReply, RaftRpc};
use crate::types::{NodeId, Raft, TypeConfig};

/// Milliseconds since the Unix epoch, stamped on proposals as the record's clock.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    })
}

/// Heartbeat and election timeout.
///
/// In openraft 0.10.1 a follower campaigns only after `last heartbeat + leader lease + a random
/// election timeout`, and the lease is `election_max_ms` (openraft `utime.rs:150`,
/// `engine/engine_impl.rs:1120`, `engine/engine_config.rs:63`). A new leader therefore takes about
/// `max + random(min, max)` plus a PreVote and a vote round. PRD home.md wants a new leader in
/// about 2-5 s; its "election 1.5-3 s" measured 4.6-6.1 s in the turmoil test, so the direct
/// preset is shorter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlTimings {
    pub heartbeat_ms: u64,
    pub election_min_ms: u64,
    pub election_max_ms: u64,
}

impl ControlTimings {
    /// Voters with a direct path between them (LAN, Tailscale).
    pub const fn direct() -> Self {
        Self {
            heartbeat_ms: 300,
            election_min_ms: 1000,
            election_max_ms: 1800,
        }
    }

    /// Voters only reachable over a relay that can restart and drop every session (PRD
    /// part4/plan.md 4.5 "릴레이 위 openraft", proposal 10 s): a follower waits lease (6 s) plus
    /// 4-6 s, so at least 10 s without a heartbeat, before it campaigns; a relay reconnect inside
    /// that starts no election. openraft gives each append (heartbeat included) the heartbeat
    /// interval as its deadline and the transport three quarters of it (openraft 0.10.1
    /// `replication/mod.rs:333`, `network/rpc_option.rs:45`), so the heartbeat must outlast a relay
    /// round trip (0.9-1.9 s): 3 s gives 2.25 s. With 0.45-0.95 s one-way latency a new leader
    /// took 12.4-15.6 s in turmoil (25 runs).
    pub const fn relay() -> Self {
        Self {
            heartbeat_ms: 3_000,
            election_min_ms: 4_000,
            election_max_ms: 6_000,
        }
    }

    /// The longest the record can go without a leader in a failover, the look-back of lease grace:
    /// a follower campaigns at most `2 x election_max_ms` after the last heartbeat, and the
    /// PreVote and vote rounds follow. `3 x election_max_ms` covers every measured failover
    /// (direct 5.4 s vs at most 3.8 s; relay 18 s vs at most 17.5 s).
    pub const fn leaderless_ms(self) -> u64 {
        3 * self.election_max_ms
    }

    /// PreVote on, so a voter coming back (Home included) never bumps the term of a healthy
    /// leader. CheckQuorum is openraft's built-in leader lease: a leader that has not heard from a
    /// quorum within `election_max_ms` refuses proposals (openraft docs/protocol/check_quorum.md).
    pub fn config(self) -> Config {
        Config {
            cluster_name: "goat2-control".to_owned(),
            heartbeat_interval: self.heartbeat_ms,
            election_timeout_min: self.election_min_ms,
            election_timeout_max: self.election_max_ms,
            enable_pre_vote: Some(true),
            ..Default::default()
        }
    }
}

pub type ProposeError = RaftError<TypeConfig, ClientWriteError<TypeConfig>>;

#[derive(Debug, thiserror::Error)]
pub enum FenceCheckError {
    /// Not the leader, or the check could not be committed.
    #[error("fence check refused: {0}")]
    Refused(ProposeError),
    /// No quorum committed the check in time.
    #[error("fence check unconfirmed: no quorum answered")]
    Unconfirmed,
    /// The record answered something other than a fence result (a newer build's entry format).
    #[error("fence check got an unexpected answer: {0:?}")]
    Unexpected(Response),
}

pub struct ControlNode {
    id: NodeId,
    raft: Raft,
    state: StateMachineStore,
    clock: Clock,
    /// The latest term whose [`Command::TermStart`] this node committed as leader.
    term_started: tokio::sync::watch::Receiver<u64>,
    /// Writes TermStart while this node exists; aborted on drop so a dropped node lets go of its
    /// `Raft` (the task holds a clone).
    term_writer: tokio::task::AbortHandle,
    /// Hands leadership back to Home (`crate::reclaim`); aborted on drop like `term_writer`.
    reclaim: tokio::task::AbortHandle,
}

impl ControlNode {
    /// Starts the node on an existing (or empty) log and its state machine. Both must outlive a
    /// restart together: a log purged behind a snapshot needs the state machine that holds the
    /// snapshot (the host opens both on its control folder).
    pub async fn start<T: ControlTransport, L: RaftLogStorage<TypeConfig>>(
        id: NodeId,
        timings: ControlTimings,
        transport: Arc<T>,
        log: L,
        state: StateMachineStore,
        clock: Clock,
    ) -> Result<Self, Fatal<TypeConfig>> {
        let config = Arc::new(
            timings
                .config()
                .validate()
                .expect("control timings are valid"),
        );
        let network = ControlNetworkFactory {
            from: id,
            transport,
        };
        let raft = Raft::new(id, config, network, log, state.clone()).await?;
        let (started_tx, term_started) = tokio::sync::watch::channel(0);
        let term_writer = tokio::spawn(write_term_starts(
            raft.clone(),
            clock.clone(),
            timings.leaderless_ms(),
            started_tx,
        ))
        .abort_handle();
        let reclaim = tokio::spawn(crate::reclaim::run_home_reclaim(
            id,
            raft.clone(),
            state.clone(),
            std::time::Duration::from_millis(timings.election_max_ms + 2 * timings.heartbeat_ms),
            std::time::Duration::from_millis(timings.heartbeat_ms),
        ))
        .abort_handle();
        Ok(Self {
            id,
            raft,
            state,
            clock,
            term_started,
            term_writer,
            reclaim,
        })
    }

    /// Forms a new record with these voters (machine id as each node's addr). Only on the first
    /// machine of a new mesh; later voters join through membership changes.
    pub async fn initialize(
        &self,
        voters: BTreeMap<NodeId, BasicNode>,
    ) -> Result<(), RaftError<TypeConfig, InitializeError<TypeConfig>>> {
        self.raft.initialize(voters).await
    }

    /// Proposes one command through the leader; returns its log index (the fencing token of
    /// whatever it grants) and the state machine's answer. On a new leader it first waits (up to
    /// `election_max_ms`) for that term's TermStart, so lease grace always starts from it.
    pub async fn propose(&self, cmd: Command) -> Result<(u64, Response), ProposeError> {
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
                return Err(RaftError::APIError(ClientWriteError::ForwardToLeader(
                    retry,
                )));
            }
        }
        let reply = self
            .raft
            .client_write(ControlEntry::new((self.clock)(), &cmd))
            .await?;
        Ok((reply.log_id.index(), reply.data))
    }

    /// Whether `fence` is still the live token of lease `key`: commits a
    /// [`Command::FenceCheck`] through the leader and answers from its applied result, at that
    /// entry's time. Call it right before a hard-to-undo action; on a follower or a cut-off leader
    /// it fails (within `election_max_ms`) instead of answering from a stale copy. Once it has said
    /// "expired", no failover makes the lease live again; only its own holder renewing it with the
    /// same token can, while nobody else has taken it (see `ControlState` lease renewal).
    pub async fn check_fence(&self, key: &str, fence: u64) -> Result<bool, FenceCheckError> {
        let limit = std::time::Duration::from_millis(self.raft.config().election_timeout_max);
        let cmd = Command::FenceCheck {
            key: key.to_owned(),
            fence,
        };
        match tokio::time::timeout(limit, self.propose(cmd)).await {
            Err(_) => Err(FenceCheckError::Unconfirmed),
            Ok(Err(e)) => Err(FenceCheckError::Refused(e)),
            Ok(Ok((_, Response::Fence { live }))) => Ok(live),
            Ok(Ok((_, other))) => Err(FenceCheckError::Unexpected(other)),
        }
    }

    /// A request from a peer, as delivered by the transport.
    pub async fn handle(&self, rpc: RaftRpc) -> RaftReply {
        transport::serve(&self.raft, rpc).await
    }

    pub async fn read<R>(&self, f: impl FnOnce(&ControlState) -> R) -> R {
        self.state.read(f).await
    }

    pub fn id(&self) -> NodeId {
        self.id
    }

    pub fn raft(&self) -> &Raft {
        &self.raft
    }

    pub async fn shutdown(&self) {
        let _ = self.raft.shutdown().await;
    }
}

impl Drop for ControlNode {
    fn drop(&mut self) {
        self.term_writer.abort();
        self.reclaim.abort();
    }
}

/// Writes [`Command::TermStart`] once per term this node leads, as soon as it leads, so lease
/// grace starts at the new leader's first commit and not at its first application command.
async fn write_term_starts(
    raft: Raft,
    clock: Clock,
    leaderless_ms: u64,
    started: tokio::sync::watch::Sender<u64>,
) {
    let mut metrics = raft.metrics();
    let mut written: Option<u64> = None;
    let term_start = Command::TermStart { leaderless_ms };
    loop {
        let m = metrics.borrow_watched().clone();
        if m.state == ServerState::Leader && written != Some(m.current_term) {
            // Refused until a quorum has acknowledged the new leader (CheckQuorum): retry while
            // this node still leads this term.
            match raft
                .client_write(ControlEntry::new(clock(), &term_start))
                .await
            {
                Ok(_) => {
                    written = Some(m.current_term);
                    started.send_replace(m.current_term);
                }
                Err(_) => {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
            }
        }
        if metrics.changed().await.is_err() {
            return;
        }
    }
}
