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
pub const ENTRY_VERSION: u16 = 1;

/// Snapshot format written by this build; a node reads snapshots up to this version and refuses
/// newer ones (they can only come from a leader updated before its followers).
pub const SNAPSHOT_VERSION: u16 = 1;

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
        let cmd = serde_json::to_value(cmd).expect("commands serialize");
        Self {
            v: ENTRY_VERSION,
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
        serde_json::from_value(self.cmd.clone()).ok()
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
    /// A command this build does not know (written by a newer node).
    #[serde(other)]
    Unknown,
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

    /// A new leader's blank entry: lease grace restarts at its first stamped entry, the
    /// [`Command::TermStart`] it writes as soon as it leads.
    pub fn apply_blank(&mut self) {
        self.term_start_pending = true;
    }

    /// Applies one committed entry at log `index`.
    pub fn apply(&mut self, index: u64, entry: &ControlEntry) -> Response {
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
                    self.leases.remove(key);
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
            } => self.placement_resolve(index, now, owner_key, target, payload_json),
            Command::PlacementStarted {
                owner_key,
                attempt,
                thread_id,
                run_id,
            } => {
                let changed = self.with_unknown(owner_key, *attempt, |a| {
                    a.state = AttemptState::Started;
                    a.thread_id = Some(thread_id.clone());
                    a.run_id = run_id.clone();
                });
                Response::PlacementRecorded { changed }
            }
            Command::PlacementNotStarted {
                owner_key,
                attempt,
                thread_id,
            } => {
                let changed = self.with_unknown(owner_key, *attempt, |a| {
                    a.state = AttemptState::NotStarted;
                    a.thread_id = thread_id.clone();
                });
                Response::PlacementRecorded { changed }
            }
            Command::PlacementRunAgain {
                owner_key,
                attempt,
                decided_by,
            } => {
                let changed = self.attempt_mut(owner_key, *attempt).is_some_and(|a| {
                    let open = a.state == AttemptState::Unknown && a.rerun_by.is_none();
                    if open {
                        a.rerun_by = Some(decided_by.clone());
                    }
                    open
                });
                Response::PlacementRecorded { changed }
            }
            Command::DesiredSet {
                key,
                spec_json,
                expected,
            } => {
                let current = self.desired.get(key).map(|d| d.generation);
                if current != *expected {
                    return Response::DesiredConflict {
                        generation: current,
                    };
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
                Response::Desired { generation }
            }
            Command::DesiredRemove { key, expected } => {
                let current = self.desired.get(key).map(|d| d.generation);
                if current != Some(*expected) {
                    return Response::DesiredConflict {
                        generation: current,
                    };
                }
                self.desired.remove(key);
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
                let firings = self.schedules.entry(task_id.clone()).or_default();
                if let Some(f) = firings.iter().find(|f| &f.occurrence == occurrence) {
                    let firing_id = f.firing_id.clone();
                    return Response::AlreadyFired {
                        firing_id,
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
                if let Some(dropped) = prune_firings(firings) {
                    let through = self.fired_through.entry(task_id.clone()).or_default();
                    if *through < dropped {
                        *through = dropped;
                    }
                }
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
                Response::InboxSeq { seq }
            }
            Command::InboxRemove { item_id } => match self.inbox.remove(item_id) {
                Some(e) => Response::InboxSeq { seq: e.seq },
                None => Response::NotFound,
            },
            Command::SetHome { machine } => {
                self.home = Some(machine.clone());
                Response::HomeSet
            }
            Command::Unknown => Response::Unsupported,
        }
    }

    /// Whether `fence` is the live token of lease `key` in this copy at `now_ms` (never earlier
    /// than the record's clock). A replica's copy can be stale: a hard-to-undo action (push,
    /// merge, send) checks through [`crate::ControlNode::check_fence`], which reads on the leader
    /// after a linearizable barrier.
    pub fn lease_fence_ok(&self, key: &str, holder: &str, fence: u64, now_ms: u64) -> bool {
        self.lease_live(key, Some(holder), fence, now_ms)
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
        match self.leases.get_mut(key) {
            Some(l) if now < l.expires_at_ms && l.holder != holder => Response::LeaseHeld {
                holder: l.holder.clone(),
                fence: l.fence,
                expires_at_ms: l.expires_at_ms,
            },
            Some(l) if now < l.expires_at_ms => {
                l.ttl_ms = ttl_ms;
                l.expires_at_ms = expires_at_ms;
                Response::LeaseGranted {
                    fence: l.fence,
                    expires_at_ms,
                }
            }
            _ => {
                let lease = Lease {
                    holder: holder.to_owned(),
                    fence: index,
                    ttl_ms,
                    expires_at_ms,
                };
                self.leases.insert(key.to_owned(), lease);
                Response::LeaseGranted {
                    fence: index,
                    expires_at_ms,
                }
            }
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
        let placement = self.placements.entry(owner_key.to_owned()).or_default();
        if let Some(latest) = placement.attempts.last() {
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
        // A new attempt only after a fenced "not started" or a person's choice on the latest.
        placement.next_attempt += 1;
        let attempt = Attempt {
            attempt: placement.next_attempt,
            fence: index,
            issued_at_ms: now,
            target: target.to_owned(),
            payload_json: payload_json.to_owned(),
            state: AttemptState::Unknown,
            thread_id: None,
            run_id: None,
            rerun_by: None,
        };
        placement.attempts.push(attempt.clone());
        prune_attempts(&mut placement.attempts, now);
        Response::Placement(Resolved::Created { attempt })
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
fn prune_attempts(attempts: &mut Vec<Attempt>, now: u64) {
    let latest = attempts.last().map(|a| a.attempt);
    attempts.retain(|a| {
        let settled = match a.state {
            AttemptState::Started => true,
            AttemptState::NotStarted => a.thread_id.is_none(),
            AttemptState::Unknown => false,
        };
        let old = a.issued_at_ms.saturating_add(ATTEMPT_RETAIN_MS) < now;
        !(settled && old && Some(a.attempt) != latest)
    });
}

/// v1 ScheduledTaskRuns.ts:322-345 on a newest-first list: past the newest [`RECEIPTS_KEPT`],
/// accepted and failed firings go and unknown ones beyond the newest [`UNKNOWN_RECEIPTS_KEPT`]
/// go; dispatching ones stay. Returns the latest occurrence that left, if any.
fn prune_firings(firings: &mut Vec<Firing>) -> Option<String> {
    let mut unknown_seen = 0;
    let mut dropped: Option<String> = None;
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
        if !keep && dropped.as_ref().is_none_or(|d| *d < f.occurrence) {
            dropped = Some(f.occurrence.clone());
        }
        keep
    });
    dropped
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

/// A snapshot file's bytes: `{"v":1,"state":{...}}`.
pub fn encode_snapshot(state: &ControlState) -> Vec<u8> {
    let doc = serde_json::json!({ "v": SNAPSHOT_VERSION, "state": state });
    serde_json::to_vec(&doc).expect("state serializes")
}

/// Reads a snapshot written by this build or an older one; refuses a newer format.
pub fn decode_snapshot(bytes: &[u8]) -> std::io::Result<ControlState> {
    #[derive(Deserialize)]
    struct Doc {
        v: u16,
        state: serde_json::Value,
    }
    let bad = |e: String| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
    let doc: Doc = serde_json::from_slice(bytes).map_err(|e| bad(e.to_string()))?;
    if doc.v > SNAPSHOT_VERSION {
        return Err(bad(format!(
            "snapshot format {} is newer than this build ({SNAPSHOT_VERSION})",
            doc.v
        )));
    }
    serde_json::from_value(doc.state).map_err(|e| bad(e.to_string()))
}

#[cfg(test)]
mod tests;
