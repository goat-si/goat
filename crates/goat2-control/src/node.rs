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
    DynTransport, ForwardError, PeerRoles, RaftReply, RaftRequest, RaftResponse, RaftRpc,
    SnapshotReceiver, WatchError, WatchUpdate, mark_superseded,
};
use crate::types::{NodeId, Raft, TypeConfig};

mod background;
mod membership;
pub use membership::{VOTER_STANDBY_KEY, encode_voter_standby_machines, voter_standby_machines};
mod proposal;
mod status;

use background::{pause_task, watch_peers, witness_watch, write_term_starts};
pub use status::MetricsView;

/// Milliseconds since the Unix epoch, stamped on proposals as the record's clock.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Env that turns the Pool off (`0` / `false` / `off`). On by default: unset, empty or any
/// other value leaves it on. A machine with it off writes nothing of the Pool into its record (no
/// founder, no Pool entry). The host's bot services read the same switch at host start, so the
/// control node and the Pool join, brain and replica of one process always agree.
pub const POOL_SWITCH_ENV: &str = "GOAT2_POOL";

/// Whether [`POOL_SWITCH_ENV`] leaves the Pool on in this process.
pub fn pool_switch_from_env() -> bool {
    pool_switch_from(std::env::var(POOL_SWITCH_ENV).ok().as_deref())
}

/// [`pool_switch_from_env`] for a raw value (`None`: unset or not UTF-8): only `0`, `false` or
/// `off` (any case, trimmed) turn the Pool off.
pub fn pool_switch_from(raw: Option<&str>) -> bool {
    !raw.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    })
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
    /// Append and snapshot traffic from the negotiated leader of a blank auto learner.
    BootstrapReplication,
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
    /// Peers that may answer again, for [`watch_peers`].
    returned: tokio::sync::mpsc::Sender<NodeId>,
    peer_watch: tokio::task::AbortHandle,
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
    /// How many times the reclaim task looked at the leader's metrics (Perf-R8 tests).
    reclaim_looks: std::sync::Arc<std::sync::atomic::AtomicU64>,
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
        if lineage.is_auto() {
            use openraft::type_config::TypeConfigExt;
            state.bind_auto_lineage(&lineage).await.map_err(|error| {
                Fatal::StorageError(openraft::StorageError::read_state_machine(
                    TypeConfig::err_from_error(&error),
                ))
            })?;
        }
        let mut config = timings.config();
        // A witness votes and stores the log but never starts an election on its own (PRD
        // part4/plan.md 4.5 "witness: goat2.raft 투표만"); openraft's per-node switch.
        config.enable_elect = campaign;
        let config = Arc::new(config.validate().expect("control timings are valid"));
        let superseded = Arc::new(tokio::sync::watch::channel(None).0);
        let dyn_transport: Arc<dyn DynTransport> = transport.clone();
        let network =
            ControlNetworkFactory::new(id, lineage.clone(), superseded.clone(), transport)
                .with_replication_backoff_cap(std::time::Duration::from_millis(
                    timings.election_min_ms,
                ));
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
        let (returned, returns) = tokio::sync::mpsc::channel(64);
        let peer_watch =
            tokio::spawn(watch_peers(raft.clone(), dyn_transport.clone(), returns)).abort_handle();
        let (hand_back_tx, hand_back) = tokio::sync::watch::channel(None);
        let reclaim_looks = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let reclaim = tokio::spawn(crate::reclaim::run_home_reclaim(
            id,
            raft.clone(),
            state.clone(),
            std::time::Duration::from_millis(timings.election_max_ms + 2 * timings.heartbeat_ms),
            std::time::Duration::from_millis(timings.heartbeat_ms),
            hand_back_tx,
            reclaim_looks.clone(),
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
            returned,
            peer_watch,
            snapshots: SnapshotReceiver::new(),
            authorizer,
            superseded,
            term_started,
            term_writer,
            reclaim,
            hand_back,
            reclaim_looks,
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

    /// `peer` may answer again (it opened a line to us, or came back online): the next call to it
    /// dials at once instead of waiting out what its silence earned it.
    pub fn peer_returned(&self, peer: NodeId) {
        self.transport.peer_returned(peer);
        // Full means resets are already on their way; openraft's own delay ends by itself.
        let _ = self.returned.try_send(peer);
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
}

impl Drop for ControlNode {
    fn drop(&mut self) {
        self.term_writer.abort();
        self.reclaim.abort();
        self.stopper.abort();
        self.peer_watch.abort();
        for task in [&self.witness, &self.pause_task].into_iter().flatten() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod switch_tests {
    use super::pool_switch_from;

    #[test]
    fn the_pool_is_on_unless_goat2_pool_turns_it_off() {
        for on in [
            None,
            Some(""),
            Some("  "),
            Some("1"),
            Some("true"),
            Some("ON"),
            Some("yes"),
        ] {
            assert!(pool_switch_from(on), "GOAT2_POOL={on:?} leaves the Pool on");
        }
        for off in ["0", "false", "off", " Off ", "FALSE", "\t0\n"] {
            assert!(
                !pool_switch_from(Some(off)),
                "GOAT2_POOL={off:?} turns the Pool off"
            );
        }
    }
}

#[cfg(test)]
#[path = "node_pool_tests.rs"]
mod pool_gate_tests;
