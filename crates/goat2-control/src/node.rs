//! One machine's control-record node: openraft wired to the stores, the transport and the
//! timings, with the leader's clock stamped on every proposal.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use openraft::async_runtime::WatchReceiver;
use openraft::errors::{ClientWriteError, Fatal, ForwardToLeader, InitializeError, RaftError};
use openraft::impls::ChangeMembers;
use openraft::storage::RaftLogStorage;
use openraft::{BasicNode, Config, Instant, ServerState};

use crate::state::{
    Command, ControlEntry, ControlState, ENTRY_VERSION, LineageId, MAX_ENTRY_BYTES,
    MAX_INLINE_PAYLOAD_BYTES, MAX_METADATA_STRING_BYTES, MachineId, POOL_FOUNDER_KEY,
    PoolBrainLease, Response, entry_format_key,
};
use crate::store::StateMachineStore;
use crate::transport::{
    self, ControlNetworkFactory, ControlProposeReply, ControlTransport, ControlWatchReply,
    DynTransport, ForwardError, RaftReply, RaftRequest, RaftResponse, RaftRpc, SnapshotReceiver,
    WatchError, WatchUpdate, mark_superseded,
};
use crate::types::{NodeId, Raft, TypeConfig};

/// Milliseconds since the Unix epoch, stamped on proposals as the record's clock.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Env that turns the Pool on (`1` / `true` / `on`). Off by default: a machine with it off
/// writes nothing of the Pool into its record (no founder, no Pool entry).
pub const POOL_SWITCH_ENV: &str = "GOAT2_POOL";

/// Whether [`POOL_SWITCH_ENV`] turns the Pool on in this process.
pub fn pool_switch_from_env() -> bool {
    std::env::var(POOL_SWITCH_ENV)
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on"))
}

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

    /// The timings for a record whose voters reach each other over these paths (one entry per
    /// voter pair, from the mesh). Every voter must run the same timings (a direct-timed follower
    /// would start elections under a relay-timed leader's 3 s heartbeat), so one relay-only pair
    /// puts the whole record on [`Self::relay`]. Voter selection prefers direct paths (PRD
    /// home.md), which keeps the direct case the normal one. A change takes effect when the host
    /// restarts the node.
    pub fn for_voter_paths(paths: impl IntoIterator<Item = VoterPath>) -> Self {
        if paths.into_iter().any(|p| p == VoterPath::Relay) {
            Self::relay()
        } else {
            Self::direct()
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
            // openraft's default (200 ms) is the deadline for a whole snapshot send: under a relay
            // round trip every send timed out and was sent again, and a joining member never
            // caught up. 10 x election max (18 s direct, 60 s relay) leaves room for a few MB.
            install_snapshot_timeout: 10 * self.election_max_ms,
            // Cap AppendEntries batch size: 128 x 96 KiB (MAX_ENTRY_BYTES) = 12 MiB, safely
            // below wire::MAX_FRAME (24 MiB) including JSON envelope overhead.
            max_payload_entries: 128,
            ..Default::default()
        }
    }
}

/// Why a write through this node did not happen.
#[derive(Debug, thiserror::Error)]
pub enum ProposeError {
    #[error(transparent)]
    Raft(#[from] RaftError<TypeConfig, ClientWriteError<TypeConfig>>),
    /// This node's record was replaced by a newer lineage: it refuses every write (fail closed).
    #[error("this record was replaced by lineage {0:?}; rejoin it")]
    Superseded(LineageId),
    /// PRD home.md: 1, 3 or 5 voters, never an even number.
    #[error("{0} voters: the record runs with 1, 3 or 5")]
    VoterCount(usize),
    /// A new Home could not put its carried state into a snapshot yet; retry.
    #[error("carried state not yet in a snapshot: {0}")]
    SeedNotSealed(String),
    /// Proposal payload or serialized log entry exceeded pre-commit bounds before Raft append.
    #[error("entry size ({actual_bytes} bytes) exceeds maximum ({max_bytes} bytes)")]
    EntryTooLarge {
        max_bytes: usize,
        actual_bytes: usize,
    },
    /// Forwarding a proposal from a follower or non-voter failed.
    #[error(transparent)]
    Forward(#[from] ForwardError),
    /// A voter (or the leader a proposal would go to) has not recorded that it applies entry
    /// format `version`: a newer-format entry it would skip is not written (retry once it has).
    #[error("node {node} has not recorded entry format {version}; not written")]
    FormatNotReady { node: NodeId, version: u16 },
    /// The voters are being changed: a newer-format entry waits until the change ends.
    #[error("the voters are changing; entry format {version} not written")]
    VotersChanging { version: u16 },
    /// This node could not confirm it leads with every committed entry applied.
    #[error("leadership not confirmed: {0}")]
    NotConfirmed(String),
}

/// Control-plane operation requested by a peer via `ControlPropose` or `ControlWatch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlAccess {
    Propose,
    Watch,
}

/// Authorization predicate for non-member callers invoking `ControlPropose` or `ControlWatch`.
pub type ControlAuthorizer = Arc<dyn Fn(NodeId, ControlAccess) -> bool + Send + Sync>;

/// How two voters reach each other (the mesh's path for the pair).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoterPath {
    /// Direct peer path.
    Direct,
    /// Only through a Pen relay.
    Relay,
}

/// Who this node is in the record.
#[derive(Clone)]
pub struct NodeConfig {
    pub id: NodeId,
    /// The record's lineage (`cluster.json`); [`LineageId::first`] for a record formed the
    /// normal way.
    pub lineage: LineageId,
    pub timings: ControlTimings,
    /// False for a witness: it votes but never starts an election itself.
    pub campaign: bool,
    /// Optional authorizer permitting non-member peers (e.g. non-voter mesh nodes) to invoke
    /// `ControlPropose` and/or `ControlWatch`. Members present in the Raft membership are always
    /// authorized.
    pub authorizer: Option<ControlAuthorizer>,
}

impl fmt::Debug for NodeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeConfig")
            .field("id", &self.id)
            .field("lineage", &self.lineage)
            .field("timings", &self.timings)
            .field("campaign", &self.campaign)
            .field("authorizer", &self.authorizer.is_some())
            .finish()
    }
}

impl NodeConfig {
    pub fn voter(id: NodeId, lineage: LineageId, timings: ControlTimings) -> Self {
        Self {
            id,
            lineage,
            timings,
            campaign: true,
            authorizer: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("new Home not started: {0}")]
pub struct NewHomeError(String);

/// The record's answer to a brain fence check ([`ControlNode::check_brain_fence`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrainFence {
    /// The fence may still answer, with the asked margin to spare.
    pub live: bool,
    /// The record's brain lease at the check (who holds it, until when).
    pub lease: Option<PoolBrainLease>,
    /// The record's clock at the check: `lease.expires_at_ms - checked_at_ms` is the time the
    /// lease had left then.
    pub checked_at_ms: u64,
}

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
    lineage: LineageId,
    raft: Raft,
    state: StateMachineStore,
    clock: Clock,
    /// Transport handle kept for forwarding proposals and watching state from peers.
    transport: Arc<dyn DynTransport>,
    /// Bounded reassembly state for incoming streamed snapshot chunks.
    snapshots: SnapshotReceiver,
    /// Optional authorizer for non-member `ControlPropose` / `ControlWatch` callers.
    authorizer: Option<ControlAuthorizer>,
    /// Set when a peer of a newer lineage is seen: this node's record was replaced by a new Home
    /// and it must rejoin (PRD home.md: the old Home "follows" the changed lineage).
    superseded: Arc<tokio::sync::watch::Sender<Option<LineageId>>>,
    /// The latest term whose [`Command::TermStart`] this node committed as leader.
    term_started: tokio::sync::watch::Receiver<u64>,
    /// Writes TermStart while this node exists; aborted on drop so a dropped node lets go of its
    /// `Raft` (the task holds a clone).
    term_writer: tokio::task::AbortHandle,
    /// Hands leadership back to Home (`crate::reclaim`); aborted on drop like `term_writer`.
    reclaim: tokio::task::AbortHandle,
    /// The reclaim task's view of the hand-back to Home (Some while leading a stand-in term).
    hand_back: tokio::sync::watch::Receiver<Option<crate::reclaim::HandBack>>,
    /// The runtime the node runs on.
    rt: tokio::runtime::Handle,
    /// A witness's last-resort election (`witness_watch`); None on a campaigning voter.
    witness: Option<tokio::task::AbortHandle>,
    /// Shuts the record down when it is superseded.
    stopper: tokio::task::AbortHandle,
    /// Election pauses for the node's `pause_task` (generation, length): only the latest
    /// pause's end switches elections back on.
    pauses: tokio::sync::watch::Sender<(u64, std::time::Duration)>,
    pause_task: Option<tokio::task::AbortHandle>,
    /// Held across "check the voters' entry formats" and the write it allows: a newer-format
    /// entry and a voter change never pass their checks at once on this leader.
    format_gate: tokio::sync::Mutex<()>,
    /// The Pool switch ([`POOL_SWITCH_ENV`] at start): off, admitting a machine records no founder.
    pool_switch: std::sync::atomic::AtomicBool,
    /// Tests: stop right after a gate check while holding the gate.
    #[cfg(test)]
    pub(crate) gate_pause: std::sync::Mutex<Option<GatePause>>,
}

/// Tests: where [`ControlNode`] stops while holding its format gate.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GateStep {
    /// A newer-format proposal passed its voter check.
    EntryChecked,
    /// A voter change passed its check.
    VotersChecked,
}

#[cfg(test)]
pub(crate) struct GatePause {
    pub step: GateStep,
    pub reached: Arc<tokio::sync::Notify>,
    pub resume: Arc<tokio::sync::Notify>,
}

impl ControlNode {
    /// Starts the node on an existing (or empty) log and its state machine. Both must outlive a
    /// restart together: a log purged behind a snapshot needs the state machine that holds the
    /// snapshot (the host opens both on its control folder).
    pub async fn start<T: ControlTransport, L: RaftLogStorage<TypeConfig>>(
        node: NodeConfig,
        transport: Arc<T>,
        log: L,
        state: StateMachineStore,
        clock: Clock,
    ) -> Result<Self, Fatal<TypeConfig>> {
        let NodeConfig {
            id,
            lineage,
            timings,
            campaign,
            authorizer,
        } = node;
        let mut config = timings.config();
        // A witness votes and stores the log but never starts an election on its own (PRD
        // part4/plan.md 4.5 "witness: goat2.raft 투표만"); openraft's per-node switch.
        config.enable_elect = campaign;
        let config = Arc::new(config.validate().expect("control timings are valid"));
        let superseded = Arc::new(tokio::sync::watch::channel(None).0);
        let dyn_transport: Arc<dyn DynTransport> = transport.clone();
        let network =
            ControlNetworkFactory::new(id, lineage.clone(), superseded.clone(), transport);
        let raft = Raft::new(id, config, network, log, state.clone()).await?;
        // Fail closed: once a newer lineage is seen, this record stops (the host persists the
        // signal in cluster.json and rejoins the new one; see ClusterInfo::superseded_by).
        let stopper = {
            let (raft, mut seen) = (raft.clone(), superseded.subscribe());
            tokio::spawn(async move {
                if seen.wait_for(|s| s.is_some()).await.is_ok() {
                    let _ = raft.shutdown().await;
                }
            })
            .abort_handle()
        };
        let (started_tx, term_started) = tokio::sync::watch::channel(0);
        let term_writer = tokio::spawn(write_term_starts(
            raft.clone(),
            clock.clone(),
            timings.leaderless_ms(),
            started_tx,
        ))
        .abort_handle();
        let (hand_back_tx, hand_back) = tokio::sync::watch::channel(None);
        let reclaim = tokio::spawn(crate::reclaim::run_home_reclaim(
            id,
            raft.clone(),
            state.clone(),
            std::time::Duration::from_millis(timings.election_max_ms + 2 * timings.heartbeat_ms),
            std::time::Duration::from_millis(timings.heartbeat_ms),
            hand_back_tx,
        ))
        .abort_handle();
        let (pauses, paused) = tokio::sync::watch::channel((0, std::time::Duration::ZERO));
        let pause_task =
            campaign.then(|| tokio::spawn(pause_task(raft.clone(), paused)).abort_handle());
        let witness = (!campaign)
            .then(|| tokio::spawn(witness_watch(id, raft.clone(), timings)).abort_handle());
        Ok(Self {
            id,
            lineage,
            raft,
            state,
            clock,
            transport: dyn_transport,
            snapshots: SnapshotReceiver::new(),
            authorizer,
            superseded,
            term_started,
            term_writer,
            reclaim,
            hand_back,
            rt: tokio::runtime::Handle::current(),
            witness,
            stopper,
            pauses,
            pause_task,
            format_gate: tokio::sync::Mutex::new(()),
            pool_switch: std::sync::atomic::AtomicBool::new(pool_switch_from_env()),
            #[cfg(test)]
            gate_pause: std::sync::Mutex::new(None),
        })
    }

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
    #[allow(clippy::too_many_arguments)]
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
        let applied = m.last_applied.expect("waited for it");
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
        self.raft
            .add_learner(id, BasicNode::new(machine), true)
            .await
            .map(|_| ())
            .map_err(ProposeError::from)
    }

    /// Makes exactly these nodes the voters (each must already be a learner or voter); others
    /// stay as learners. Refuses an even count (PRD home.md: 1, 3 or 5 voters, never 2); which
    /// machines vote is the host's choice (always-on, direct paths first).
    pub async fn set_voters(
        &self,
        voters: std::collections::BTreeSet<NodeId>,
    ) -> Result<(), ProposeError> {
        self.writable()?;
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
    async fn gate_paused(&self, step: GateStep) {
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
    async fn formats_at_least(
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

    /// A newer-format entry is written only while every voter has recorded that format and no
    /// voter change is under way: a voter that skipped it would hold another record.
    async fn format_ready(&self, version: u16) -> Result<(), ProposeError> {
        let membership = self
            .raft
            .metrics()
            .borrow_watched()
            .membership_config
            .membership()
            .clone();
        if membership.get_joint_config().len() > 1 {
            return Err(ProposeError::VotersChanging { version });
        }
        let voters: Vec<NodeId> = membership.voter_ids().collect();
        self.formats_at_least(voters, version).await
    }

    /// This node's clock (the one it stamps entries with), as a requester's `wall_ms`.
    pub fn now_ms(&self) -> u64 {
        (self.clock)()
    }

    /// Whether this node runs with the Pool on ([`POOL_SWITCH_ENV`] at start, or as set).
    pub fn pool_enabled(&self) -> bool {
        self.pool_switch.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Turns the Pool on or off for this node (tests; the host takes [`POOL_SWITCH_ENV`]).
    pub fn set_pool_enabled(&self, on: bool) {
        self.pool_switch
            .store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// This node's lineage.
    pub fn lineage(&self) -> &LineageId {
        &self.lineage
    }

    /// The newer lineage this node has seen, if any: from then on it refuses writes and its
    /// record is shut down. The host persists it (`ClusterInfo::superseded_by`) so a restart
    /// does not bring the old record back, and rejoins the new one.
    pub fn superseded(&self) -> tokio::sync::watch::Receiver<Option<LineageId>> {
        self.superseded.subscribe()
    }

    fn writable(&self) -> Result<(), ProposeError> {
        match self.superseded.borrow().clone() {
            Some(newer) => Err(ProposeError::Superseded(newer)),
            None => Ok(()),
        }
    }

    /// Holds this node's elections off for `for_` (capped at 2 minutes): PRD part4/plan.md 4.5,
    /// "릴레이가 내려간다고 알리면 선거를 잠시 멈춤" (a relay announcing a restart drops every
    /// relayed line at once, which would otherwise look like a dead leader). A leader keeps leading.
    pub fn pause_elections(&self, for_: std::time::Duration) {
        let for_ = for_.min(std::time::Duration::from_secs(120));
        self.pauses.send_modify(|(generation, d)| {
            *generation += 1;
            *d = for_;
        });
    }

    /// Forms a new record with these voters (machine id as each node's addr). Only on the first
    /// machine of a new mesh; later voters join through membership changes.
    pub async fn initialize(
        &self,
        voters: BTreeMap<NodeId, BasicNode>,
    ) -> Result<(), RaftError<TypeConfig, InitializeError<TypeConfig>>> {
        self.raft.initialize(voters).await
    }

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
            self.format_ready(version).await?;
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

    fn is_authorized(&self, from: NodeId, access: ControlAccess) -> bool {
        let m = self.raft.metrics().borrow_watched().clone();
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

    /// A request from a peer, as delivered by the transport. A peer of another lineage is
    /// refused; a newer one also marks this node superseded.
    pub async fn handle(&self, request: RaftRequest) -> RaftResponse {
        if request.lineage != self.lineage {
            if request.lineage > self.lineage {
                mark_superseded(&self.superseded, &request.lineage);
            }
            return RaftResponse::OtherLineage {
                current: self.lineage.clone(),
            };
        }
        let reply = match request.rpc {
            RaftRpc::ControlPropose { from, origin, cmd } => {
                RaftReply::ControlPropose(self.handle_control_propose(from, origin, cmd).await)
            }
            RaftRpc::ControlWatch { from, since_index } => {
                RaftReply::ControlWatch(self.handle_control_watch(from, since_index).await)
            }
            rpc => transport::serve(&self.raft, &self.snapshots, rpc).await,
        };
        RaftResponse::Reply(reply)
    }

    async fn handle_control_propose(
        &self,
        from: NodeId,
        origin: LineageId,
        cmd: Command,
    ) -> ControlProposeReply {
        if !self.is_authorized(from, ControlAccess::Propose) {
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
        if !self.is_authorized(from, ControlAccess::Watch) {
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
}

impl Drop for ControlNode {
    fn drop(&mut self) {
        self.term_writer.abort();
        self.reclaim.abort();
        self.stopper.abort();
        for task in [&self.witness, &self.pause_task].into_iter().flatten() {
            task.abort();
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

/// Applies election pauses in the node's own runtime: off while a pause runs, back on when the
/// latest one ends.
async fn pause_task(
    raft: Raft,
    mut paused: tokio::sync::watch::Receiver<(u64, std::time::Duration)>,
) {
    loop {
        if paused.changed().await.is_err() {
            return;
        }
        loop {
            let (generation, length) = *paused.borrow_and_update();
            raft.runtime_config().elect(false);
            tokio::select! {
                _ = tokio::time::sleep(length) => {
                    if paused.borrow().0 == generation {
                        raft.runtime_config().elect(true);
                        break;
                    }
                }
                changed = paused.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

/// A witness never campaigns in the normal course, but it can be the only voter left holding the
/// newest entries (the leader crashed right after replicating to it): then it refuses every vote
/// from the campaigner and nobody could ever lead. So after `3 x election_max_ms` without a
/// leader (longer than any campaigner needs, see [`ControlTimings::leaderless_ms`]) it runs one
/// election itself, and as leader it hands over at once to a voter that has caught up.
async fn witness_watch(id: NodeId, raft: Raft, timings: ControlTimings) {
    let leaderless = std::time::Duration::from_millis(timings.leaderless_ms());
    let heartbeat = std::time::Duration::from_millis(timings.heartbeat_ms);
    let between_tries = std::time::Duration::from_millis(timings.election_max_ms);
    let started = tokio::time::Instant::now();
    let mut last_try: Option<tokio::time::Instant> = None;
    let mut tick = tokio::time::interval(heartbeat);
    loop {
        tick.tick().await;
        // One election or hand-over attempt per election timeout at most (a transfer pending in
        // openraft must not be restarted every tick).
        if last_try.is_some_and(|t| t.elapsed() < between_tries) {
            continue;
        }
        let m = raft.metrics().borrow_watched().clone();
        if m.state == ServerState::Leader {
            // Hand over to a voter that is caught up and acknowledged within two heartbeats.
            let membership = m.membership_config.membership();
            let fresh = |voter: &NodeId| {
                m.heartbeat
                    .as_ref()
                    .and_then(|h| h.get(voter).cloned().flatten())
                    .is_some_and(|t| t.elapsed() < heartbeat * 2)
            };
            let target = m.replication.as_ref().and_then(|r| {
                r.iter()
                    .filter(|(voter, _)| {
                        **voter != id && membership.voter_ids().any(|v| v == **voter)
                    })
                    .find(|(voter, matched)| {
                        matched.map(|l| l.index()) >= m.last_log_index && fresh(voter)
                    })
                    .map(|(voter, _)| *voter)
            });
            if let Some(to) = target {
                last_try = Some(tokio::time::Instant::now());
                let _ = raft.trigger().transfer_leader(to).await;
            }
            continue;
        }
        // A follower keeps naming its last leader after that one is gone: go by the last contact,
        // or, never contacted since this node started, by how long it has been up.
        let quiet = match m.last_leader_contact.as_ref() {
            Some(t) => t.elapsed() >= leaderless,
            None => started.elapsed() >= leaderless,
        };
        // A Candidate too: a lost vote reply would otherwise leave it waiting forever, since its
        // own election timer is off.
        if matches!(m.state, ServerState::Follower | ServerState::Candidate) && quiet {
            last_try = Some(tokio::time::Instant::now());
            let _ = raft.trigger().elect(true).await;
        }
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

#[cfg(test)]
#[path = "node_pool_tests.rs"]
mod pool_gate_tests;
