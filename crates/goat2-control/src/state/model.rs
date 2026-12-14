use super::*;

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
    Hub {
        command: Box<HubCommand>,
    },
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
            Self::Hub { .. } => HUB_ENTRY_VERSION,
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
    HubApplied {
        generation: u64,
        roster_revision: u64,
        revision: u64,
    },
    HubRefused {
        reason: String,
    },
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
