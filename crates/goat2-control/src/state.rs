//! The control record's state machine: pure and deterministic, so every voter that applies the
//! same entries holds the same state. Time comes only from the leader's stamp on each entry.
//!
//! Fencing (PRD home.md "임대와 순번"): the committed log index of the entry that grants a lease,
//! creates a placement attempt or fires a schedule is its fencing token. Indexes only grow, so a
//! receiver that remembers the highest token it saw refuses an older holder (Kleppmann).

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// A machine's id in the mesh: `MachineRef.nodeId` (goat2-contracts), the persisted device id.
pub type MachineId = String;

/// Entry format written by this build. A node applies entries up to this version; newer ones are
/// answered `Unsupported` and change nothing, and their command is not even decoded (its fields
/// may have changed). Updates go leader last (PRD part4/plan.md 4.5 "기기 사이 버전 차이"), so a
/// follower is never older than the entries the leader writes.
///
/// Freeze rule: version 1's apply semantics are frozen from the first goat2-host build that runs
/// the record (host wiring, Part 4 stage D). Until then no record exists anywhere, so apply rules
/// may still change under version 1; after it, any change to how an entry is applied needs a new
/// version, with the old version's rules kept for replay.
///
/// Version 2 adds the Pool commands ([`pool`]) and nothing else: every other command is still
/// written and applied as version 1, so a version-1 build keeps reading them. Version 3 adds the
/// brain commands ([`pool_brain`]); the version-2 commands are still written as version 2.
pub const ENTRY_VERSION: u16 = 3;

mod pool;
mod pool_brain;
pub use pool::{
    POOL_ENTRY_VERSION, PoolBots, PoolMain, PoolMember, PoolRefusal, pool_display_name,
    pool_member_key,
};
pub use pool_brain::{
    MAX_BRAIN_SKEW_MS, MAX_BRAIN_TTL_MS, POOL_BRAIN_ENTRY_VERSION, PendingTakeover, PoolBrainLease,
    pool_worker_key,
};

/// Desired-state key under which node `id` records the newest entry format its build applies
/// ([`ControlState::entry_format_of`]). Written with `DesiredSet`, a format-1 command every build
/// applies the same way, so the record itself knows which voters can read a newer format.
pub fn entry_format_key(node: u64) -> String {
    format!("control/format/{node}")
}

/// Desired-state key naming the node whose machine formed the Pool: the leader that admitted the
/// first other machine (or a record's only voter). Its machine decides the main bot first.
pub const POOL_FOUNDER_KEY: &str = "pool/founder";

/// Desired-state key by which node `node` says its machine holds no main bot (a worker), so
/// it does not hold up other machines' claims as founder.
pub fn pool_no_main_key(node: u64) -> String {
    format!("pool/no-main/{node}")
}

/// Snapshot format written by this build (v2 = `G2CS` binary zstd); a node reads snapshots up to
/// this version (including legacy JSON v1) and refuses newer ones.
pub const SNAPSHOT_VERSION: u16 = 2;

/// Four-byte magic prefix for versioned binary zstd-compressed control snapshots (v2+).
pub const SNAPSHOT_MAGIC: [u8; 4] = *b"G2CS";

/// Strict inline JSON payload cap for placement and desired state commands (64 KiB).
pub const MAX_INLINE_PAYLOAD_BYTES: usize = 64 * 1024;

/// Maximum raw byte length of metadata string fields (`thread_id`, `run_id`, `decided_by`)
/// written into placement attempts (4 KiB).
pub const MAX_METADATA_STRING_BYTES: usize = 4 * 1024;

/// Maximum serialized byte size of a single `ControlEntry` accepted for Raft proposal (96 KiB).
pub const MAX_ENTRY_BYTES: usize = 96 * 1024;

/// Maximum total estimated state size allowed in `ControlState` (6 MiB), keeping snapshots
/// safely inside both `MAX_SNAPSHOT_UNCOMPRESSED_BYTES` and `MAX_SNAPSHOT_COMPRESSED_BYTES`
/// even for incompressible payloads.
pub const MAX_STATE_BUDGET_BYTES: usize = 6 * 1024 * 1024;

/// Maximum uncompressed JSON payload bytes accepted in a control snapshot (16 MiB).
pub const MAX_SNAPSHOT_UNCOMPRESSED_BYTES: usize = 16 * 1024 * 1024;

/// Maximum compressed binary snapshot bytes accepted on disk or over the wire (8 MiB).
pub const MAX_SNAPSHOT_COMPRESSED_BYTES: usize = 8 * 1024 * 1024;

/// Chunk size for streaming binary snapshots across peers (256 KiB).
pub const SNAPSHOT_CHUNK_BYTES: usize = 256 * 1024;

/// Maximum chunk count allowed for a single streamed snapshot transfer.
pub const MAX_SNAPSHOT_CHUNKS: u32 =
    MAX_SNAPSHOT_COMPRESSED_BYTES.div_ceil(SNAPSHOT_CHUNK_BYTES) as u32;

/// How long a settled placement attempt is kept (v1 RETAIN_MS, PlacementReservations.ts:14 @
/// 916b5ccc1b2). Only the latest attempt decides (PlacementAttempts.ts:201-235). As v1's prune
/// (:366-381) only settled attempts that are not the latest and older than this go: started ones,
/// and not-started ones that left no idle thread to clean up; unknown ones always stay, so a late
/// start of a run-again attempt still lands.
pub const ATTEMPT_RETAIN_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// Fire receipts kept per scheduled task, newest first (v1 SCHEDULED_TASK_RECENT_RUNS = 7,
/// packages/contracts/src/scheduledTaskRecentRuns.ts:11 @ 916b5ccc1b2). Beyond them, as v1's prune
/// (ScheduledTaskRuns.ts:322-345): accepted and failed firings go, the newest
/// [`UNKNOWN_RECEIPTS_KEPT`] unknown ones stay, and dispatching ones always stay.
pub const RECEIPTS_KEPT: usize = 7;
pub const UNKNOWN_RECEIPTS_KEPT: usize = 5;

/// One log payload: the format version, the proposing leader's clock and the command. The command
/// stays raw JSON until [`ControlState::apply`] has checked `v`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlEntry {
    pub v: u16,
    pub at_ms: u64,
    pub cmd: serde_json::Value,
    /// The lineage whose tokens (attempts, generations, fences, firings) the command names. Two
    /// promotions split from one record share a lineage number and can hand out equal tokens, so
    /// a record refuses an entry from another lineage instead of matching a token it never issued.
    /// None on entries written before the field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<LineageId>,
}

impl ControlEntry {
    pub fn new(at_ms: u64, cmd: &Command) -> Self {
        let v = cmd.entry_version();
        let cmd = serde_json::to_value(cmd).expect("commands serialize");
        Self {
            v,
            at_ms,
            cmd,
            origin: None,
        }
    }

    /// The same entry, naming the lineage its tokens came from.
    pub fn from_lineage(mut self, origin: LineageId) -> Self {
        self.origin = Some(origin);
        self
    }

    /// The command, if this build can read it.
    pub fn command(&self) -> Option<Command> {
        if self.v > ENTRY_VERSION {
            return None;
        }
        let cmd: Command = serde_json::from_value(self.cmd.clone()).ok()?;
        // A command newer than the format its entry claims is not applied: a version-1 build
        // would not have applied it either, and every voter must agree.
        (cmd.entry_version() <= self.v).then_some(cmd)
    }
}

impl fmt::Display for ControlEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{} @{} {}", self.v, self.at_ms, self.cmd)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Command {
    /// Written by a new leader as soon as it leads: lease grace counts from here (PRD home.md
    /// "임대 유예는 새 리더의 첫 커밋부터 센다"; the blank entry before it carries no time).
    /// `leaderless_ms` is the longest the record can have been without a leader before this
    /// (no holder could renew in that time); only leases that expired within it get grace.
    TermStart {
        #[serde(default)]
        leaderless_ms: u64,
    },
    /// Take or renew a named lease (bot owner, PRD home.md "봇 넘겨받기 15초").
    LeaseAcquire {
        key: String,
        holder: MachineId,
        ttl_ms: u64,
    },
    /// Extend the holder's lease; refused unless `fence` is still the lease's token.
    LeaseRenew {
        key: String,
        holder: MachineId,
        fence: u64,
        ttl_ms: u64,
    },
    LeaseRelease {
        key: String,
        holder: MachineId,
        fence: u64,
    },
    /// Where an owner's work runs: v1 PlacementAttempts.resolve.
    PlacementResolve {
        owner_key: String,
        target: MachineId,
        payload_json: String,
    },
    /// The target's own record says the attempt started (v1 recordStarted).
    PlacementStarted {
        owner_key: String,
        attempt: u64,
        thread_id: String,
        run_id: Option<String>,
    },
    /// The target's fenced record says it never started (v1 recordNotStarted).
    PlacementNotStarted {
        owner_key: String,
        attempt: u64,
        thread_id: Option<String>,
    },
    /// A person chose "Run again, it may duplicate" on an unknown attempt (v1 chooseRunAgain).
    PlacementRunAgain {
        owner_key: String,
        attempt: u64,
        decided_by: String,
    },
    /// Desired state with a generation number; `expected` is compare-and-set (None = must be new).
    DesiredSet {
        key: String,
        spec_json: String,
        expected: Option<u64>,
    },
    DesiredRemove {
        key: String,
        expected: u64,
    },
    /// Fire one occurrence of a scheduled task once (PRD home.md "예약 발사").
    ScheduleFire {
        task_id: String,
        occurrence: String,
        firing_id: String,
    },
    /// The dispatch receipt of a firing (v1 ScheduledTaskRuns dispatch_status).
    ScheduleReceipt {
        firing_id: String,
        dispatch: Dispatch,
    },
    /// Add an inbox item to the shared order; ids and kind only, never the body.
    InboxPut {
        item_id: String,
        kind: String,
        machine: MachineId,
        thread_id: Option<String>,
    },
    InboxRemove {
        item_id: String,
    },
    SetHome {
        machine: MachineId,
    },
    /// Is `fence` the live token of lease `key`, held by `holder`, at this entry's time?
    /// Committed, so its clock stays in the record and a later failover can never revive a lease
    /// it found expired. The holder matters after two promotions split from one record: both
    /// issue tokens with the same lineage number, so a token alone can collide. (Entries written
    /// before the field existed carry none and check the token alone.)
    FenceCheck {
        key: String,
        fence: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        holder: Option<MachineId>,
    },
    /// Make `bot_id` on `machine` the Pool's main bot unless one is set (compare-and-set on an
    /// empty slot). Answered [`Response::PoolMain`] with the main that holds the slot afterwards.
    PoolMainClaim {
        bot_id: String,
        machine: MachineId,
        /// The claiming machine's node: a node other than the founder waits for the founder.
        node: u64,
    },
    /// Add `machine`'s member bot `bot_id` to the Pool once; a repeat gets the first entry back.
    /// `name` is its name on the machine, `machine_label` the machine's name for a suffix.
    PoolMemberImport {
        machine: MachineId,
        machine_label: String,
        bot_id: String,
        name: String,
    },
    /// Take, renew or wait for the Pool's brain lease ([`pool_brain`]); answered
    /// [`Response::PoolBrain`]. Refused for a worker machine.
    PoolBrainAcquire {
        machine: MachineId,
        node: u64,
        ttl_ms: u64,
        /// The requester's clock when it asked ([`MAX_BRAIN_SKEW_MS`]).
        wall_ms: u64,
        /// How long the requester has waited on its monotonic clock since the record's answer
        /// showed its pending takeover (0 when it has not); a takeover needs a full ttl of it.
        #[serde(default)]
        waited_ms: u64,
    },
    /// Is `fence` still `machine`'s live brain lease with `margin_ms` to spare, at this entry's
    /// time? Answered [`Response::PoolBrainFence`]; changes nothing but the clock.
    PoolBrainCheck {
        machine: MachineId,
        fence: u64,
        margin_ms: u64,
        /// The requester's clock when it asked ([`MAX_BRAIN_SKEW_MS`]).
        wall_ms: u64,
    },
    /// The primary computer (`Some`, never a worker) or Auto (`None`); answered
    /// [`Response::PoolPrimary`].
    PoolPrimarySet {
        machine: Option<MachineId>,
    },
    /// A command this build does not know (written by a newer node).
    #[serde(other)]
    Unknown,
}

impl Command {
    /// The entry format this command needs: [`POOL_BRAIN_ENTRY_VERSION`] for the brain commands,
    /// [`POOL_ENTRY_VERSION`] for the other Pool commands, 1 for the rest (so a version-1 voter
    /// keeps applying them).
    pub fn entry_version(&self) -> u16 {
        match self {
            _ if self.is_brain() => POOL_BRAIN_ENTRY_VERSION,
            Self::PoolMainClaim { .. } | Self::PoolMemberImport { .. } => POOL_ENTRY_VERSION,
            _ => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Response {
    #[default]
    None,
    LeaseGranted {
        fence: u64,
        expires_at_ms: u64,
    },
    LeaseHeld {
        holder: MachineId,
        fence: u64,
        expires_at_ms: u64,
    },
    LeaseReleased,
    /// The given fence is not the lease's current token; `current` is it, if any.
    StaleFence {
        current: Option<u64>,
    },
    Placement(Resolved),
    /// A placement record matched (true) or was already settled / not found (false).
    PlacementRecorded {
        changed: bool,
    },
    Desired {
        generation: u64,
    },
    DesiredConflict {
        generation: Option<u64>,
    },
    Fired {
        fence: u64,
    },
    AlreadyFired {
        firing_id: String,
        dispatch: Dispatch,
    },
    /// The occurrence is not a fixed-width RFC 3339 UTC time (`2026-12-01T09:00:00.000Z`).
    BadOccurrence,
    /// The occurrence is at or before one whose receipt was already dropped from history.
    OccurrencePassed {
        through: String,
    },
    Receipt {
        dispatch: Dispatch,
        changed: bool,
    },
    NotFound,
    InboxSeq {
        seq: u64,
    },
    HomeSet,
    TermStarted,
    Fence {
        live: bool,
    },
    Unsupported,
    /// Refused, nothing applied: the entry names tokens of lineage `origin`, this record is
    /// `current`. Tokens from a superseded record are void here.
    OtherLineage {
        origin: LineageId,
        current: LineageId,
    },
    /// Refused, nothing applied: an inline payload exceeded [`MAX_INLINE_PAYLOAD_BYTES`].
    PayloadTooLarge {
        max_bytes: usize,
        actual_bytes: usize,
    },
    /// Refused, nothing applied: applying this state-growing command would exceed
    /// [`MAX_STATE_BUDGET_BYTES`].
    StateFull {
        max_bytes: usize,
        estimated_bytes: usize,
    },
    /// The Pool's main bot after a claim; `won` when it is the claimant's (also on its retry).
    PoolMain {
        bot_id: String,
        machine: MachineId,
        fence: u64,
        won: bool,
    },
    /// Nothing decided: the Pool's founder `founder` has neither claimed the main nor said it holds
    /// none, and it decides first.
    PoolMainWait {
        founder: u64,
    },
    /// A member bot's Pool entry; `created` when this command made it. `source_name` is the name
    /// the entry was imported under (a retry may send another); None from a W2-Pool-1 leader.
    PoolMember {
        key: String,
        name: String,
        created: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_name: Option<String>,
    },
    /// The brain lease after an acquire; `granted` when the requester holds it now.
    PoolBrain {
        lease: PoolBrainLease,
        granted: bool,
    },
    /// A brain fence check: `live` when the fence may still answer; `lease` is the record's.
    PoolBrainFence {
        live: bool,
        lease: Option<PoolBrainLease>,
        /// The record's clock at the check.
        checked_at_ms: u64,
    },
    /// The primary computer after a set (None = Auto).
    PoolPrimary {
        machine: Option<MachineId>,
    },
    /// Refused, nothing applied.
    PoolRefused {
        reason: PoolRefusal,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptState {
    Unknown,
    Started,
    NotStarted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub attempt: u64,
    /// Log index of the entry that created it: the attempt's fencing token.
    pub fence: u64,
    pub issued_at_ms: u64,
    pub target: MachineId,
    /// The launch exactly as first sent; every resend of this attempt sends it again.
    pub payload_json: String,
    pub state: AttemptState,
    pub thread_id: Option<String>,
    pub run_id: Option<String>,
    pub rerun_by: Option<String>,
}

/// v1 PlacementAttempts `Resolved` without `Pruned`: the counter and the latest attempt are
/// never dropped here, so a gap cannot happen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Resolved {
    /// A new attempt: send it.
    Created { attempt: Attempt },
    /// The latest attempt is unknown on this target: send the same attempt and payload again.
    Resend { attempt: Attempt },
    /// Already started: start nothing.
    Started { attempt: Attempt },
    /// Unknown on another target: nothing may go anywhere else.
    PinnedElsewhere { attempt: Attempt },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dispatch {
    Dispatching,
    Accepted,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lease {
    pub holder: MachineId,
    pub fence: u64,
    pub ttl_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Placement {
    /// Never lowered, so an attempt number never repeats (v1 placement_attempt_counters).
    pub next_attempt: u64,
    /// Oldest first; the last one is the latest allocated attempt.
    pub attempts: Vec<Attempt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Desired {
    pub spec_json: String,
    /// Log index of the entry that set it: never repeats, even after a remove and re-create.
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Firing {
    pub firing_id: String,
    pub occurrence: String,
    pub fence: u64,
    pub fired_at_ms: u64,
    pub dispatch: Dispatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxEntry {
    pub seq: u64,
    pub kind: String,
    pub machine: MachineId,
    pub thread_id: Option<String>,
}

/// Atomic O(1) cache of [`ControlState::estimated_bytes`]. Excluded from serialization and
/// equality so snapshots and state comparisons depend only on replicated data.
pub(crate) struct BudgetCache(std::sync::atomic::AtomicUsize);

impl BudgetCache {
    const UNSET: usize = usize::MAX;

    pub(crate) const fn new() -> Self {
        Self(std::sync::atomic::AtomicUsize::new(Self::UNSET))
    }

    fn get(&self) -> Option<usize> {
        let v = self.0.load(std::sync::atomic::Ordering::Relaxed);
        (v != Self::UNSET).then_some(v)
    }

    fn set(&self, v: usize) {
        self.0
            .store(v.min(Self::UNSET - 1), std::sync::atomic::Ordering::Relaxed);
    }

    fn clear(&self) {
        self.0
            .store(Self::UNSET, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Default for BudgetCache {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for BudgetCache {
    fn clone(&self) -> Self {
        Self(std::sync::atomic::AtomicUsize::new(
            self.0.load(std::sync::atomic::Ordering::Relaxed),
        ))
    }
}

impl PartialEq for BudgetCache {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for BudgetCache {}

impl fmt::Debug for BudgetCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("BudgetCache").field(&self.get()).finish()
    }
}

/// Exact byte length of `s` when serialized as a JSON string by `serde_json` (including quotes
/// and `\u00XX` / two-byte escapes for control characters, quotes, and backslashes).
pub(crate) fn json_str_len(s: &str) -> usize {
    let mut len = 2usize; // opening and closing quotes
    for &b in s.as_bytes() {
        len = len.saturating_add(match b {
            b'"' | b'\\' | 0x08 | 0x0c | b'\n' | b'\r' | b'\t' => 2,
            0x00..=0x1f => 6,
            _ => 1,
        });
    }
    len
}

fn opt_json_str_len(s: &Option<String>) -> usize {
    s.as_deref().map_or(4, json_str_len)
}

fn lease_bytes(key: &str, holder: &str) -> usize {
    json_str_len(key)
        .saturating_add(json_str_len(holder))
        .saturating_add(128)
}

fn attempt_bytes(a: &Attempt) -> usize {
    224usize
        .saturating_add(json_str_len(&a.target))
        .saturating_add(json_str_len(&a.payload_json))
        .saturating_add(opt_json_str_len(&a.thread_id))
        .saturating_add(opt_json_str_len(&a.run_id))
        .saturating_add(opt_json_str_len(&a.rerun_by))
}

fn desired_bytes(key: &str, spec_json: &str) -> usize {
    json_str_len(key)
        .saturating_add(json_str_len(spec_json))
        .saturating_add(64)
}

fn firing_bytes(firing_id: &str, occurrence: &str) -> usize {
    json_str_len(firing_id)
        .saturating_add(json_str_len(occurrence))
        .saturating_add(144)
}

fn inbox_bytes(item_id: &str, kind: &str, machine: &str, thread_id: &Option<String>) -> usize {
    json_str_len(item_id)
        .saturating_add(json_str_len(kind))
        .saturating_add(json_str_len(machine))
        .saturating_add(opt_json_str_len(thread_id))
        .saturating_add(88)
}

/// Everything the record holds. Kept small (snapshots of a few MB at most).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlState {
    /// Highest leader stamp applied; never goes back when a leader's clock is behind.
    pub clock_ms: u64,
    /// A blank entry (a new leader) was applied and no stamped entry has followed yet.
    pub term_start_pending: bool,
    pub home: Option<MachineId>,
    pub leases: BTreeMap<String, Lease>,
    pub placements: BTreeMap<String, Placement>,
    pub desired: BTreeMap<String, Desired>,
    /// task id -> firings, newest first.
    pub schedules: BTreeMap<String, Vec<Firing>>,
    /// task id -> latest occurrence whose firing left the history; no occurrence at or before it
    /// fires any more. A scheduler fires occurrences in time order and does not back-fill missed
    /// ones (v1 computes the next run from now: ScheduledTaskRuns.ts:623-640 @ 916b5ccc1b2), so an
    /// older first submission is a missed run, refused like a repeat. Occurrences are scheduled
    /// times as fixed-width RFC 3339 UTC, so text order is time order.
    pub fired_through: BTreeMap<String, String>,
    pub inbox: BTreeMap<String, InboxEntry>,
    pub inbox_next_seq: u64,
    /// Which record this is (see [`LineageId`]).
    #[serde(default)]
    pub lineage: LineageId,
    /// Set on the first state of a new lineage: the record it was recovered from and how far
    /// this machine had applied it. Entries the old record committed after that are not here
    /// (the person confirmed the old Home is gone); the host shows it.
    #[serde(default)]
    pub recovered_from: Option<RecoveredFrom>,
    /// The Pool's main bot, imported member bots ([`pool`]), primary computer and brain lease
    /// ([`pool_brain`]). Absent while empty, so records
    /// and snapshots written before it existed read as empty and empty ones encode as before.
    #[serde(default, skip_serializing_if = "PoolBots::is_empty")]
    pub pool: PoolBots,
    #[serde(skip)]
    pub(crate) cached_bytes: BudgetCache,
}

/// A record's lineage: `n` grows with each new Home started on a broken record, and `id` (unique
/// per promotion, e.g. the promoting machine id plus a nonce) tells apart two promotions a split
/// mesh made from the same record. Ordered by (n, id): the higher one wins, the lower is superseded.
/// The record formed the normal way is `{n: 1, id: ""}`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "LineageWire")]
pub struct LineageId {
    pub n: u64,
    pub id: String,
}

/// Reads a lineage as written by slice 3 (`cluster.json` held a bare number) or as now.
#[derive(Deserialize)]
#[serde(untagged)]
enum LineageWire {
    Number(u64),
    Full { n: u64, id: String },
}

impl From<LineageWire> for LineageId {
    fn from(w: LineageWire) -> Self {
        match w {
            LineageWire::Number(n) => Self {
                n,
                id: String::new(),
            },
            LineageWire::Full { n, id } => Self { n, id },
        }
    }
}

impl Default for LineageId {
    fn default() -> Self {
        Self::first()
    }
}

impl LineageId {
    pub fn first() -> Self {
        Self {
            n: 1,
            id: String::new(),
        }
    }

    /// The lineage a promotion from this one starts.
    pub fn next(&self, id: impl Into<String>) -> Self {
        Self {
            n: self.n + 1,
            id: id.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveredFrom {
    pub lineage: LineageId,
    pub applied_index: u64,
}

/// Bits of a token below the lineage: a lineage's log index stays under 2^40 (a trillion entries).
pub const TOKEN_LINEAGE_SHIFT: u32 = 40;

impl ControlState {
    /// Prepares this state, applied up to log index `applied_index` of the old record, as the
    /// first state of `lineage` (PRD home.md "이 기기를 새 Home으로 ... 새 계보 ID"). Leases,
    /// placements and receipts carry over with their tokens; new tokens order above every token of
    /// every earlier lineage, including ones this machine never saw.
    ///
    /// What the old record committed after `applied_index` (on voters that are gone) is lost: a
    /// placement attempt created there is unknown here, so its late `PlacementStarted` is ignored
    /// and the work may be placed again; a firing receipted there may fire again. A promotion is
    /// person-confirmed for a record that cannot recover, so this is the accepted cost; the host
    /// shows `recovered_from` (old lineage and the index it reached) with the new Home so a person
    /// can check for duplicates, and every token issued here stays above the lost ones, so a stale
    /// holder from the lost suffix is still refused.
    pub fn into_new_lineage(mut self, applied_index: u64, lineage: LineageId) -> Self {
        self.recovered_from = Some(RecoveredFrom {
            lineage: self.lineage.clone(),
            applied_index,
        });
        self.lineage = lineage;
        self.term_start_pending = false;
        self.cached_bytes.clear();
        self
    }

    /// The token for log index `index` of this lineage: the index itself on the first lineage,
    /// `(n - 1) << 40 | index` after, so a later lineage's tokens are above an earlier one's
    /// whatever its log reached.
    pub fn token(&self, index: u64) -> u64 {
        debug_assert!(
            index < 1 << TOKEN_LINEAGE_SHIFT,
            "log index {index} reaches the lineage bits"
        );
        if self.lineage.n <= 1 {
            index
        } else {
            ((self.lineage.n - 1) << TOKEN_LINEAGE_SHIFT) | index
        }
    }

    /// Deterministic escape-aware upper bound on the JSON-serialized size of the replicated
    /// control state. Maintained incrementally in O(1) across `apply` mutations and enforced
    /// against [`MAX_STATE_BUDGET_BYTES`] so the state machine can never grow past snapshot
    /// encoding limits even under adversarial control-character escaping.
    pub fn estimated_bytes(&self) -> usize {
        if let Some(cached) = self.cached_bytes.get() {
            return cached;
        }
        let total = self.recompute_estimated_bytes();
        self.cached_bytes.set(total);
        total
    }

    fn recompute_estimated_bytes(&self) -> usize {
        let mut total = 320usize;
        if let Some(home) = &self.home {
            total = total.saturating_add(json_str_len(home));
        }
        for (k, l) in &self.leases {
            total = total.saturating_add(lease_bytes(k, &l.holder));
        }
        for (k, p) in &self.placements {
            total = total.saturating_add(json_str_len(k).saturating_add(64));
            for a in &p.attempts {
                total = total.saturating_add(attempt_bytes(a));
            }
        }
        for (k, d) in &self.desired {
            total = total.saturating_add(desired_bytes(k, &d.spec_json));
        }
        for (k, firings) in &self.schedules {
            total = total.saturating_add(json_str_len(k).saturating_add(16));
            for f in firings {
                total = total.saturating_add(firing_bytes(&f.firing_id, &f.occurrence));
            }
        }
        for (k, through) in &self.fired_through {
            total = total.saturating_add(
                json_str_len(k)
                    .saturating_add(json_str_len(through))
                    .saturating_add(16),
            );
        }
        for (k, e) in &self.inbox {
            total = total.saturating_add(inbox_bytes(k, &e.kind, &e.machine, &e.thread_id));
        }
        total = total.saturating_add(json_str_len(&self.lineage.id));
        if let Some(rec) = &self.recovered_from {
            total = total.saturating_add(json_str_len(&rec.lineage.id).saturating_add(64));
        }
        if let Some(main) = &self.pool.main {
            total = total.saturating_add(pool::pool_main_bytes(main));
        }
        for (k, m) in &self.pool.members {
            total = total.saturating_add(pool::pool_member_bytes(k, m));
        }
        if let Some(primary) = &self.pool.primary_machine {
            total = total.saturating_add(pool_brain::primary_bytes(primary));
        }
        if let Some(lease) = &self.pool.brain_lease {
            total = total.saturating_add(pool_brain::brain_bytes(lease));
        }
        total
    }

    fn adjust_budget(&mut self, added: usize, removed: usize) {
        let cur = self.estimated_bytes();
        let next = cur.saturating_add(added).saturating_sub(removed);
        self.cached_bytes.set(next);
    }

    fn check_budget(&self, added_bytes: usize) -> Option<Response> {
        let estimated_bytes = self.estimated_bytes();
        if estimated_bytes.saturating_add(added_bytes) > MAX_STATE_BUDGET_BYTES {
            Some(Response::StateFull {
                max_bytes: MAX_STATE_BUDGET_BYTES,
                estimated_bytes,
            })
        } else {
            None
        }
    }

    /// A new leader's blank entry: lease grace restarts at its first stamped entry, the
    /// [`Command::TermStart`] it writes as soon as it leads.
    pub fn apply_blank(&mut self) {
        self.term_start_pending = true;
    }

    /// Applies one committed entry at log `index`.
    pub fn apply(&mut self, index: u64, entry: &ControlEntry) -> Response {
        let resp = self.apply_inner(index, entry);
        debug_assert_eq!(
            self.estimated_bytes(),
            self.recompute_estimated_bytes(),
            "running state budget cache drifted"
        );
        resp
    }

    fn apply_inner(&mut self, index: u64, entry: &ControlEntry) -> Response {
        if let Some(origin) = entry.origin.as_ref().filter(|o| **o != self.lineage) {
            return Response::OtherLineage {
                origin: origin.clone(),
                current: self.lineage.clone(),
            };
        }
        // Every token below derives from this (see token()).
        let index = self.token(index);
        let Some(cmd) = entry.command() else {
            return Response::Unsupported;
        };
        let before = self.clock_ms;
        self.clock_ms = self.clock_ms.max(entry.at_ms);
        if self.term_start_pending {
            self.term_start_pending = false;
            // Another command can only precede TermStart in a race; it grants no look-back.
            let leaderless_ms = match cmd {
                Command::TermStart { leaderless_ms } => leaderless_ms,
                _ => 0,
            };
            self.start_term_grace(before, leaderless_ms);
        }
        let now = self.clock_ms;
        match &cmd {
            Command::TermStart { .. } => Response::TermStarted,
            Command::FenceCheck { key, fence, holder } => Response::Fence {
                live: self.lease_live(key, holder.as_deref(), *fence, now),
            },
            Command::LeaseAcquire {
                key,
                holder,
                ttl_ms,
            } => self.lease_acquire(index, now, key, holder, *ttl_ms),
            Command::LeaseRenew {
                key,
                holder,
                fence,
                ttl_ms,
            } => self.lease_renew(now, key, holder, *fence, *ttl_ms),
            Command::LeaseRelease { key, holder, fence } => match self.leases.get(key) {
                Some(l) if l.fence == *fence && &l.holder == holder => {
                    if let Some(removed) = self.leases.remove(key) {
                        self.adjust_budget(0, lease_bytes(key, &removed.holder));
                    }
                    Response::LeaseReleased
                }
                other => Response::StaleFence {
                    current: other.map(|l| l.fence),
                },
            },
            Command::PlacementResolve {
                owner_key,
                target,
                payload_json,
            } => {
                if payload_json.len() > MAX_INLINE_PAYLOAD_BYTES {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_INLINE_PAYLOAD_BYTES,
                        actual_bytes: payload_json.len(),
                    };
                }
                self.placement_resolve(index, now, owner_key, target, payload_json)
            }
            Command::PlacementStarted {
                owner_key,
                attempt,
                thread_id,
                run_id,
            } => {
                if thread_id.len() > MAX_METADATA_STRING_BYTES {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: thread_id.len(),
                    };
                }
                if let Some(rid) = run_id
                    && rid.len() > MAX_METADATA_STRING_BYTES
                {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: rid.len(),
                    };
                }
                let Some(a) = self
                    .attempt_ref(owner_key, *attempt)
                    .filter(|a| a.state == AttemptState::Unknown)
                else {
                    return Response::PlacementRecorded { changed: false };
                };
                let old_bytes = attempt_bytes(a);
                let new_thread = Some(thread_id.clone());
                let new_bytes = 224usize
                    .saturating_add(json_str_len(&a.target))
                    .saturating_add(json_str_len(&a.payload_json))
                    .saturating_add(opt_json_str_len(&new_thread))
                    .saturating_add(opt_json_str_len(run_id))
                    .saturating_add(opt_json_str_len(&a.rerun_by));
                let net_added = new_bytes.saturating_sub(old_bytes);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                let changed = self.with_unknown(owner_key, *attempt, |a| {
                    a.state = AttemptState::Started;
                    a.thread_id = new_thread;
                    a.run_id = run_id.clone();
                });
                if changed {
                    self.adjust_budget(new_bytes, old_bytes);
                }
                Response::PlacementRecorded { changed }
            }
            Command::PlacementNotStarted {
                owner_key,
                attempt,
                thread_id,
            } => {
                if let Some(tid) = thread_id
                    && tid.len() > MAX_METADATA_STRING_BYTES
                {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: tid.len(),
                    };
                }
                let Some(a) = self
                    .attempt_ref(owner_key, *attempt)
                    .filter(|a| a.state == AttemptState::Unknown)
                else {
                    return Response::PlacementRecorded { changed: false };
                };
                let old_bytes = attempt_bytes(a);
                let new_bytes = 224usize
                    .saturating_add(json_str_len(&a.target))
                    .saturating_add(json_str_len(&a.payload_json))
                    .saturating_add(opt_json_str_len(thread_id))
                    .saturating_add(opt_json_str_len(&a.run_id))
                    .saturating_add(opt_json_str_len(&a.rerun_by));
                let net_added = new_bytes.saturating_sub(old_bytes);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                let changed = self.with_unknown(owner_key, *attempt, |a| {
                    a.state = AttemptState::NotStarted;
                    a.thread_id = thread_id.clone();
                });
                if changed {
                    self.adjust_budget(new_bytes, old_bytes);
                }
                Response::PlacementRecorded { changed }
            }
            Command::PlacementRunAgain {
                owner_key,
                attempt,
                decided_by,
            } => {
                if decided_by.len() > MAX_METADATA_STRING_BYTES {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: decided_by.len(),
                    };
                }
                let Some(a) = self
                    .attempt_ref(owner_key, *attempt)
                    .filter(|a| a.state == AttemptState::Unknown && a.rerun_by.is_none())
                else {
                    return Response::PlacementRecorded { changed: false };
                };
                let old_bytes = attempt_bytes(a);
                let new_rerun = Some(decided_by.clone());
                let new_bytes = 224usize
                    .saturating_add(json_str_len(&a.target))
                    .saturating_add(json_str_len(&a.payload_json))
                    .saturating_add(opt_json_str_len(&a.thread_id))
                    .saturating_add(opt_json_str_len(&a.run_id))
                    .saturating_add(opt_json_str_len(&new_rerun));
                let net_added = new_bytes.saturating_sub(old_bytes);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                let changed = self.attempt_mut(owner_key, *attempt).is_some_and(|a| {
                    let open = a.state == AttemptState::Unknown && a.rerun_by.is_none();
                    if open {
                        a.rerun_by = new_rerun;
                    }
                    open
                });
                if changed {
                    self.adjust_budget(new_bytes, old_bytes);
                }
                Response::PlacementRecorded { changed }
            }
            Command::DesiredSet {
                key,
                spec_json,
                expected,
            } => {
                if spec_json.len() > MAX_INLINE_PAYLOAD_BYTES {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_INLINE_PAYLOAD_BYTES,
                        actual_bytes: spec_json.len(),
                    };
                }
                let current = self.desired.get(key).map(|d| d.generation);
                if current != *expected {
                    return Response::DesiredConflict {
                        generation: current,
                    };
                }
                let new_entry_bytes = desired_bytes(key, spec_json);
                let old_entry_bytes = self
                    .desired
                    .get(key)
                    .map_or(0, |old| desired_bytes(key, &old.spec_json));
                let net_added = new_entry_bytes.saturating_sub(old_entry_bytes);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                let generation = index;
                let spec_json = spec_json.clone();
                self.desired.insert(
                    key.clone(),
                    Desired {
                        spec_json,
                        generation,
                    },
                );
                self.adjust_budget(new_entry_bytes, old_entry_bytes);
                Response::Desired { generation }
            }
            Command::DesiredRemove { key, expected } => {
                let current = self.desired.get(key).map(|d| d.generation);
                if current != Some(*expected) {
                    return Response::DesiredConflict {
                        generation: current,
                    };
                }
                if let Some(removed) = self.desired.remove(key) {
                    self.adjust_budget(0, desired_bytes(key, &removed.spec_json));
                }
                Response::Desired {
                    generation: *expected,
                }
            }
            Command::ScheduleFire {
                task_id,
                occurrence,
                firing_id,
            } => {
                // Text order must be time order for the dropped-history watermark below.
                if !canonical_occurrence(occurrence) {
                    return Response::BadOccurrence;
                }
                // A firing id names one firing (v1's primary key): a repeat gets that firing back.
                let taken = self
                    .schedules
                    .values()
                    .flatten()
                    .find(|f| &f.firing_id == firing_id);
                if let Some(f) = taken {
                    return Response::AlreadyFired {
                        firing_id: f.firing_id.clone(),
                        dispatch: f.dispatch,
                    };
                }
                if let Some(f) = self
                    .schedules
                    .get(task_id)
                    .and_then(|firings| firings.iter().find(|f| &f.occurrence == occurrence))
                {
                    return Response::AlreadyFired {
                        firing_id: f.firing_id.clone(),
                        dispatch: f.dispatch,
                    };
                }
                if let Some(through) = self.fired_through.get(task_id)
                    && occurrence <= through
                {
                    return Response::OccurrencePassed {
                        through: through.clone(),
                    };
                }
                let new_task_bytes = if !self.schedules.contains_key(task_id) {
                    json_str_len(task_id).saturating_add(16)
                } else {
                    0
                };
                let added_firing = firing_bytes(firing_id, occurrence);
                // Conservative: account for a potential new fired_through entry on prune as well.
                let watermark_headroom = if !self.fired_through.contains_key(task_id) {
                    json_str_len(task_id)
                        .saturating_add(json_str_len(occurrence))
                        .saturating_add(16)
                } else {
                    0
                };
                let check_added = new_task_bytes
                    .saturating_add(added_firing)
                    .saturating_add(watermark_headroom);
                if let Some(full) = self.check_budget(check_added) {
                    return full;
                }
                let firings = self.schedules.entry(task_id.clone()).or_default();
                firings.insert(
                    0,
                    Firing {
                        firing_id: firing_id.clone(),
                        occurrence: occurrence.clone(),
                        fence: index,
                        fired_at_ms: now,
                        dispatch: Dispatch::Dispatching,
                    },
                );
                let (dropped, pruned_bytes) = prune_firings(firings);
                let mut total_added = new_task_bytes.saturating_add(added_firing);
                let mut total_removed = pruned_bytes;
                if let Some(dropped) = dropped {
                    match self.fired_through.get_mut(task_id) {
                        Some(through) => {
                            if *through < dropped {
                                total_removed = total_removed.saturating_add(json_str_len(through));
                                total_added = total_added.saturating_add(json_str_len(&dropped));
                                *through = dropped;
                            }
                        }
                        None => {
                            total_added = total_added.saturating_add(
                                json_str_len(task_id)
                                    .saturating_add(json_str_len(&dropped))
                                    .saturating_add(16),
                            );
                            self.fired_through.insert(task_id.clone(), dropped);
                        }
                    }
                }
                self.adjust_budget(total_added, total_removed);
                Response::Fired { fence: index }
            }
            Command::ScheduleReceipt {
                firing_id,
                dispatch,
            } => {
                let found = self
                    .schedules
                    .values_mut()
                    .flatten()
                    .find(|f| &f.firing_id == firing_id);
                let Some(firing) = found else {
                    return Response::NotFound;
                };
                let changed = receipt_moves(firing.dispatch, *dispatch);
                if changed {
                    firing.dispatch = *dispatch;
                }
                Response::Receipt {
                    dispatch: firing.dispatch,
                    changed,
                }
            }
            Command::InboxPut {
                item_id,
                kind,
                machine,
                thread_id,
            } => {
                if let Some(e) = self.inbox.get(item_id) {
                    return Response::InboxSeq { seq: e.seq };
                }
                let added = inbox_bytes(item_id, kind, machine, thread_id);
                if let Some(full) = self.check_budget(added) {
                    return full;
                }
                self.inbox_next_seq += 1;
                let seq = self.inbox_next_seq;
                self.inbox.insert(
                    item_id.clone(),
                    InboxEntry {
                        seq,
                        kind: kind.clone(),
                        machine: machine.clone(),
                        thread_id: thread_id.clone(),
                    },
                );
                self.adjust_budget(added, 0);
                Response::InboxSeq { seq }
            }
            Command::InboxRemove { item_id } => match self.inbox.remove(item_id) {
                Some(e) => {
                    self.adjust_budget(0, inbox_bytes(item_id, &e.kind, &e.machine, &e.thread_id));
                    Response::InboxSeq { seq: e.seq }
                }
                None => Response::NotFound,
            },
            Command::SetHome { machine } => {
                let new_len = json_str_len(machine);
                let old_len = self.home.as_deref().map_or(0, json_str_len);
                let net_added = new_len.saturating_sub(old_len);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                self.home = Some(machine.clone());
                self.adjust_budget(new_len, old_len);
                Response::HomeSet
            }
            Command::PoolMainClaim {
                bot_id,
                machine,
                node,
            } => self.pool_main_claim(index, now, bot_id, machine, *node),
            Command::PoolMemberImport {
                machine,
                machine_label,
                bot_id,
                name,
            } => self.pool_member_import(index, now, machine, machine_label, bot_id, name),
            Command::PoolBrainAcquire {
                machine,
                node,
                ttl_ms,
                wall_ms,
                waited_ms,
            } => self.pool_brain_acquire(
                index,
                now,
                pool_brain::BrainAsk {
                    machine,
                    node: *node,
                    ttl_ms: *ttl_ms,
                    wall_ms: *wall_ms,
                    waited_ms: *waited_ms,
                },
            ),
            Command::PoolBrainCheck {
                machine,
                fence,
                margin_ms,
                wall_ms,
            } => self.pool_brain_check(now, machine, *fence, *margin_ms, *wall_ms),
            Command::PoolPrimarySet { machine } => self.pool_primary_set(machine.as_deref()),
            Command::Unknown => Response::Unsupported,
        }
    }

    /// The Pool's founder node ([`POOL_FOUNDER_KEY`]), if one is recorded.
    pub fn pool_founder(&self) -> Option<u64> {
        self.desired
            .get(POOL_FOUNDER_KEY)
            .and_then(|d| d.spec_json.trim().parse().ok())
    }

    /// Compare-and-set on the empty main slot ([`pool`]); while it is empty only the founder's
    /// machine may take it, until the founder says it holds no main bot.
    fn pool_main_claim(
        &mut self,
        index: u64,
        now: u64,
        bot_id: &str,
        machine: &str,
        node: u64,
    ) -> Response {
        if let Some(actual_bytes) = pool::over_cap(&[bot_id, machine]) {
            return Response::PayloadTooLarge {
                max_bytes: MAX_METADATA_STRING_BYTES,
                actual_bytes,
            };
        }
        if !pool::fields_ok(&[bot_id, machine], bot_id) {
            return Response::PoolRefused {
                reason: PoolRefusal::BadField,
            };
        }
        if let Some(main) = &self.pool.main {
            return Response::PoolMain {
                bot_id: main.bot_id.clone(),
                machine: main.machine.clone(),
                fence: main.fence,
                won: main.bot_id == bot_id && main.machine == machine,
            };
        }
        if let Some(founder) = self.pool_founder()
            && founder != node
            && !self.desired.contains_key(&pool_no_main_key(founder))
        {
            return Response::PoolMainWait { founder };
        }
        let main = PoolMain {
            bot_id: bot_id.to_owned(),
            machine: machine.to_owned(),
            fence: index,
            claimed_at_ms: now,
        };
        let added = pool::pool_main_bytes(&main);
        if let Some(full) = self.check_budget(added) {
            return full;
        }
        self.pool.main = Some(main);
        self.adjust_budget(added, 0);
        Response::PoolMain {
            bot_id: bot_id.to_owned(),
            machine: machine.to_owned(),
            fence: index,
            won: true,
        }
    }

    /// Imports a member bot once per (machine, bot id) under a name unique in the Pool ([`pool`]).
    fn pool_member_import(
        &mut self,
        index: u64,
        now: u64,
        machine: &str,
        machine_label: &str,
        bot_id: &str,
        name: &str,
    ) -> Response {
        if let Some(actual_bytes) = pool::over_cap(&[machine, machine_label, bot_id, name]) {
            return Response::PayloadTooLarge {
                max_bytes: MAX_METADATA_STRING_BYTES,
                actual_bytes,
            };
        }
        if !pool::fields_ok(&[machine, machine_label, bot_id, name], bot_id) {
            return Response::PoolRefused {
                reason: PoolRefusal::BadField,
            };
        }
        let key = pool_member_key(machine, bot_id);
        if let Some(existing) = self.pool.members.get(&key) {
            return Response::PoolMember {
                key,
                name: existing.name.clone(),
                created: false,
                source_name: Some(existing.source_name.clone()),
            };
        }
        let member = PoolMember {
            bot_id: bot_id.to_owned(),
            machine: machine.to_owned(),
            machine_label: machine_label.trim().to_owned(),
            source_name: name.to_owned(),
            name: pool_display_name(&self.pool.members, name, machine_label),
            fence: index,
            imported_at_ms: now,
        };
        let added = pool::pool_member_bytes(&key, &member);
        if let Some(full) = self.check_budget(added) {
            return full;
        }
        let name = member.name.clone();
        let source_name = Some(member.source_name.clone());
        self.pool.members.insert(key.clone(), member);
        self.adjust_budget(added, 0);
        Response::PoolMember {
            key,
            name,
            created: true,
            source_name,
        }
    }

    /// Whether `fence` is the live token of lease `key` in this copy at `now_ms` (never earlier
    /// than the record's clock). A replica's copy can be stale: a hard-to-undo action (push,
    /// merge, send) checks through [`crate::ControlNode::check_fence`], which reads on the leader
    /// after a linearizable barrier.
    pub fn lease_fence_ok(&self, key: &str, holder: &str, fence: u64, now_ms: u64) -> bool {
        self.lease_live(key, Some(holder), fence, now_ms)
    }

    /// The newest entry format node `node` has recorded it applies (1 when it recorded none: a
    /// build from before the record kept formats).
    pub fn entry_format_of(&self, node: u64) -> u16 {
        self.desired
            .get(&entry_format_key(node))
            .and_then(|d| d.spec_json.trim().parse::<u16>().ok())
            .unwrap_or(1)
            .max(1)
    }

    fn lease_live(&self, key: &str, holder: Option<&str>, fence: u64, now_ms: u64) -> bool {
        let now = self.clock_ms.max(now_ms);
        self.leases.get(key).is_some_and(|l| {
            l.fence == fence && holder.is_none_or(|h| l.holder == h) && now < l.expires_at_ms
        })
    }

    /// Leases still live when the record could last have had a working leader get a full ttl from
    /// the new leader's first stamped entry (PRD home.md: "임대 유예는 새 리더의 첫 커밋부터
    /// 센다"), so a failover never expires them all at once. That moment is the later of the last
    /// committed stamp (the old leader was serving then) and `now - leaderless_ms` (the longest a
    /// failover leaves the record without a leader). A lease already expired by then stays
    /// expired: a holder could have renewed it, and the record may already have said it was gone.
    fn start_term_grace(&mut self, last_stamp: u64, leaderless_ms: u64) {
        let now = self.clock_ms;
        let cutoff = last_stamp.max(now.saturating_sub(leaderless_ms));
        for lease in self.leases.values_mut() {
            if lease.expires_at_ms > cutoff {
                lease.expires_at_ms = lease.expires_at_ms.max(now.saturating_add(lease.ttl_ms));
            }
        }
        self.brain_term_grace(last_stamp, now);
    }

    fn lease_acquire(
        &mut self,
        index: u64,
        now: u64,
        key: &str,
        holder: &str,
        ttl_ms: u64,
    ) -> Response {
        let expires_at_ms = now.saturating_add(ttl_ms);
        if let Some(l) = self.leases.get_mut(key) {
            if now < l.expires_at_ms && l.holder != holder {
                return Response::LeaseHeld {
                    holder: l.holder.clone(),
                    fence: l.fence,
                    expires_at_ms: l.expires_at_ms,
                };
            }
            if now < l.expires_at_ms {
                l.ttl_ms = ttl_ms;
                l.expires_at_ms = expires_at_ms;
                return Response::LeaseGranted {
                    fence: l.fence,
                    expires_at_ms,
                };
            }
        }
        let new_bytes = lease_bytes(key, holder);
        let old_bytes = self
            .leases
            .get(key)
            .map_or(0, |old| lease_bytes(key, &old.holder));
        let net_added = new_bytes.saturating_sub(old_bytes);
        if let Some(full) = self.check_budget(net_added) {
            return full;
        }
        let lease = Lease {
            holder: holder.to_owned(),
            fence: index,
            ttl_ms,
            expires_at_ms,
        };
        self.leases.insert(key.to_owned(), lease);
        self.adjust_budget(new_bytes, old_bytes);
        Response::LeaseGranted {
            fence: index,
            expires_at_ms,
        }
    }

    /// Renewal goes by token: while nobody else holds the lease, its holder may renew it even
    /// after it lapsed or a fence check found it expired, and the same token is live again. Safe,
    /// since no other holder was granted in between; a receiver must not remember "expired" per
    /// token, only the highest token it has seen.
    fn lease_renew(
        &mut self,
        now: u64,
        key: &str,
        holder: &str,
        fence: u64,
        ttl_ms: u64,
    ) -> Response {
        match self.leases.get_mut(key) {
            // Still the record's token: nobody took the lease in between, even if it lapsed.
            Some(l) if l.fence == fence && l.holder == holder => {
                l.ttl_ms = ttl_ms;
                l.expires_at_ms = now.saturating_add(ttl_ms);
                Response::LeaseGranted {
                    fence,
                    expires_at_ms: l.expires_at_ms,
                }
            }
            other => Response::StaleFence {
                current: other.map(|l| l.fence),
            },
        }
    }

    /// v1 PlacementAttempts.ts:201-235 @ 916b5ccc1b2, the latest attempt decides.
    fn placement_resolve(
        &mut self,
        index: u64,
        now: u64,
        owner_key: &str,
        target: &str,
        payload_json: &str,
    ) -> Response {
        if let Some(latest) = self
            .placements
            .get(owner_key)
            .and_then(|p| p.attempts.last())
        {
            if latest.state == AttemptState::Started {
                return Response::Placement(Resolved::Started {
                    attempt: latest.clone(),
                });
            }
            if latest.state == AttemptState::Unknown && latest.rerun_by.is_none() {
                let attempt = latest.clone();
                return Response::Placement(if attempt.target == target {
                    Resolved::Resend { attempt }
                } else {
                    Resolved::PinnedElsewhere { attempt }
                });
            }
        }
        let new_owner_bytes = if !self.placements.contains_key(owner_key) {
            json_str_len(owner_key).saturating_add(64)
        } else {
            0
        };
        let attempt = Attempt {
            attempt: self.placements.get(owner_key).map_or(0, |p| p.next_attempt) + 1,
            fence: index,
            issued_at_ms: now,
            target: target.to_owned(),
            payload_json: payload_json.to_owned(),
            state: AttemptState::Unknown,
            thread_id: None,
            run_id: None,
            rerun_by: None,
        };
        let added = new_owner_bytes.saturating_add(attempt_bytes(&attempt));
        if let Some(full) = self.check_budget(added) {
            return full;
        }
        let placement = self.placements.entry(owner_key.to_owned()).or_default();
        // A new attempt only after a fenced "not started" or a person's choice on the latest.
        placement.next_attempt = attempt.attempt;
        placement.attempts.push(attempt.clone());
        let pruned_bytes = prune_attempts(&mut placement.attempts, now);
        self.adjust_budget(added, pruned_bytes);
        Response::Placement(Resolved::Created { attempt })
    }

    fn attempt_ref(&self, owner_key: &str, attempt: u64) -> Option<&Attempt> {
        let placement = self.placements.get(owner_key)?;
        placement.attempts.iter().find(|a| a.attempt == attempt)
    }

    fn attempt_mut(&mut self, owner_key: &str, attempt: u64) -> Option<&mut Attempt> {
        let placement = self.placements.get_mut(owner_key)?;
        placement.attempts.iter_mut().find(|a| a.attempt == attempt)
    }

    /// v1 recordStarted / recordNotStarted (PlacementAttempts.ts:259-274): only an unknown attempt changes.
    fn with_unknown(
        &mut self,
        owner_key: &str,
        attempt: u64,
        f: impl FnOnce(&mut Attempt),
    ) -> bool {
        match self.attempt_mut(owner_key, attempt) {
            Some(a) if a.state == AttemptState::Unknown => {
                f(a);
                true
            }
            _ => false,
        }
    }
}

/// v1 ScheduledTaskRuns.ts:500-539 @ 916b5ccc1b2, reduced to the dispatch receipt: "accepted"
/// never moves; "failed" moves only to "accepted" (the launch message showed up later);
/// "dispatching" and "unknown" take any later receipt.
fn receipt_moves(from: Dispatch, to: Dispatch) -> bool {
    match from {
        Dispatch::Accepted => false,
        Dispatch::Failed => to == Dispatch::Accepted,
        Dispatch::Dispatching | Dispatch::Unknown => to != from && to != Dispatch::Dispatching,
    }
}

/// v1 PlacementAttempts.ts:366-381: drops settled attempts older than [`ATTEMPT_RETAIN_MS`] that
/// are not the latest and left nothing to clean up; the latest and every unknown attempt stay.
/// Returns the total estimated bytes freed by pruned attempts.
fn prune_attempts(attempts: &mut Vec<Attempt>, now: u64) -> usize {
    let latest = attempts.last().map(|a| a.attempt);
    let mut removed = 0usize;
    attempts.retain(|a| {
        let settled = match a.state {
            AttemptState::Started => true,
            AttemptState::NotStarted => a.thread_id.is_none(),
            AttemptState::Unknown => false,
        };
        let old = a.issued_at_ms.saturating_add(ATTEMPT_RETAIN_MS) < now;
        let keep = !(settled && old && Some(a.attempt) != latest);
        if !keep {
            removed = removed.saturating_add(attempt_bytes(a));
        }
        keep
    });
    removed
}

/// v1 ScheduledTaskRuns.ts:322-345 on a newest-first list: past the newest [`RECEIPTS_KEPT`],
/// accepted and failed firings go and unknown ones beyond the newest [`UNKNOWN_RECEIPTS_KEPT`]
/// go; dispatching ones stay. Returns the latest occurrence that left and total bytes freed.
fn prune_firings(firings: &mut Vec<Firing>) -> (Option<String>, usize) {
    let mut unknown_seen = 0;
    let mut dropped: Option<String> = None;
    let mut removed = 0usize;
    let mut position = 0;
    firings.retain(|f| {
        position += 1;
        if f.dispatch == Dispatch::Unknown {
            unknown_seen += 1;
        }
        let keep = position <= RECEIPTS_KEPT
            || match f.dispatch {
                Dispatch::Dispatching => true,
                Dispatch::Unknown => unknown_seen <= UNKNOWN_RECEIPTS_KEPT,
                Dispatch::Accepted | Dispatch::Failed => false,
            };
        if !keep {
            removed = removed.saturating_add(firing_bytes(&f.firing_id, &f.occurrence));
            if dropped.as_ref().is_none_or(|d| *d < f.occurrence) {
                dropped = Some(f.occurrence.clone());
            }
        }
        keep
    });
    (dropped, removed)
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ`: the one occurrence format, so text order is time order.
fn canonical_occurrence(o: &str) -> bool {
    let b = o.as_bytes();
    b.len() == 24
        && b.iter().enumerate().all(|(i, &c)| match i {
            4 | 7 => c == b'-',
            10 => c == b'T',
            13 | 16 => c == b':',
            19 => c == b'.',
            23 => c == b'Z',
            _ => c.is_ascii_digit(),
        })
        && {
            let num = |r: std::ops::Range<usize>| o[r].parse::<u32>().unwrap_or(u32::MAX);
            let (year, month) = (num(0..4), num(5..7));
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let days = match month {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 if leap => 29,
                2 => 28,
                _ => 0,
            };
            (1..=days).contains(&num(8..10))
                && num(11..13) < 24
                && num(14..16) < 60
                && num(17..19) < 60
        }
}

/// Encodes `state` into the bounded, versioned binary zstd format:
/// `SNAPSHOT_MAGIC` (4 bytes) || `SNAPSHOT_VERSION` (2-byte LE) || `zstd(JSON)`.
///
/// Fails with [`std::io::ErrorKind::InvalidData`] if the serialized JSON exceeds
/// [`MAX_SNAPSHOT_UNCOMPRESSED_BYTES`] or the encoded output exceeds
/// [`MAX_SNAPSHOT_COMPRESSED_BYTES`].
pub fn try_encode_snapshot(state: &ControlState) -> std::io::Result<Vec<u8>> {
    let bad = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
    let json = serde_json::to_vec(state).map_err(|e| bad(e.to_string()))?;
    if json.len() > MAX_SNAPSHOT_UNCOMPRESSED_BYTES {
        return Err(bad(format!(
            "snapshot uncompressed payload ({} bytes) exceeds limit ({MAX_SNAPSHOT_UNCOMPRESSED_BYTES})",
            json.len()
        )));
    }
    let compressed = zstd::encode_all(&json[..], 3)?;
    let total = SNAPSHOT_MAGIC.len() + 2 + compressed.len();
    if total > MAX_SNAPSHOT_COMPRESSED_BYTES {
        return Err(bad(format!(
            "snapshot compressed size ({total} bytes) exceeds limit ({MAX_SNAPSHOT_COMPRESSED_BYTES})"
        )));
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&SNAPSHOT_MAGIC);
    out.extend_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
    out.extend_from_slice(&compressed);
    Ok(out)
}

/// Encodes `state` into the versioned binary zstd snapshot format.
/// Panics only if `state` exceeds the snapshot size caps; prefer [`try_encode_snapshot`] on
/// fallible paths.
pub fn encode_snapshot(state: &ControlState) -> Vec<u8> {
    try_encode_snapshot(state).expect("control snapshot encodes within bounds")
}

/// Decodes a bounded snapshot written by this build (binary zstd v2) or an earlier JSON v1
/// snapshot; refuses newer format versions, invalid headers, oversized inputs, and oversized
/// decompressed payloads (defending against decompression bombs).
pub fn decode_snapshot(bytes: &[u8]) -> std::io::Result<ControlState> {
    use std::io::Read;

    let bad = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
    if bytes.is_empty() {
        return Err(bad("snapshot is empty".to_owned()));
    }
    if bytes[0] == b'{' {
        if bytes.len() > MAX_SNAPSHOT_UNCOMPRESSED_BYTES {
            return Err(bad(format!(
                "JSON snapshot size ({} bytes) exceeds limit ({MAX_SNAPSHOT_UNCOMPRESSED_BYTES})",
                bytes.len()
            )));
        }
        #[derive(Deserialize)]
        struct JsonDoc {
            v: u16,
            state: serde_json::Value,
        }
        let doc: JsonDoc = serde_json::from_slice(bytes).map_err(|e| bad(e.to_string()))?;
        if doc.v > SNAPSHOT_VERSION {
            return Err(bad(format!(
                "snapshot format {} is newer than this build ({SNAPSHOT_VERSION})",
                doc.v
            )));
        }
        if doc.v != 1 {
            return Err(bad(format!(
                "JSON snapshot format {} is not supported (expected 1)",
                doc.v
            )));
        }
        return serde_json::from_value(doc.state).map_err(|e| bad(e.to_string()));
    }

    if bytes.len() > MAX_SNAPSHOT_COMPRESSED_BYTES {
        return Err(bad(format!(
            "snapshot compressed size ({} bytes) exceeds limit ({MAX_SNAPSHOT_COMPRESSED_BYTES})",
            bytes.len()
        )));
    }
    let header_len = SNAPSHOT_MAGIC.len() + 2;
    if bytes.len() < header_len {
        return Err(bad("snapshot header truncated".to_owned()));
    }
    if bytes[..SNAPSHOT_MAGIC.len()] != SNAPSHOT_MAGIC {
        return Err(bad("invalid snapshot header magic".to_owned()));
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version < 2 || version > SNAPSHOT_VERSION {
        return Err(bad(format!(
            "binary snapshot format {version} is not supported by this build (supported: 2..={SNAPSHOT_VERSION})"
        )));
    }
    let decoder = zstd::stream::read::Decoder::new(&bytes[header_len..])
        .map_err(|e| bad(format!("invalid snapshot compression stream: {e}")))?;
    let mut limited = decoder.take((MAX_SNAPSHOT_UNCOMPRESSED_BYTES + 1) as u64);
    let mut json = Vec::new();
    limited
        .read_to_end(&mut json)
        .map_err(|e| bad(format!("snapshot decompression failed: {e}")))?;
    if json.len() > MAX_SNAPSHOT_UNCOMPRESSED_BYTES {
        return Err(bad(format!(
            "snapshot decompressed payload exceeds limit ({MAX_SNAPSHOT_UNCOMPRESSED_BYTES} bytes)"
        )));
    }
    serde_json::from_slice(&json).map_err(|e| bad(e.to_string()))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pool_tests;

#[cfg(test)]
mod pool_brain_tests;
