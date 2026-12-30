//! The Board projector (Cycle 07, C07a): board history, membership, receipts and plan in, one revisioned
//! [BoardPatch] stream out, so the phone shows a board from the Rust SSOT and never re-derives it in JavaScript.
//!
//! A [BoardProjector] holds any number of scopes, each keyed by a [BoardScopeKey] (account generation, environment,
//! machine, board, epoch). A scope starts with [BoardProjector::reset] (a board read plus, optionally, members, plan,
//! summary and the viewer's membership), takes live changes with [BoardProjector::apply], and hands the UI compact
//! patches with [BoardProjector::drain]. The types here are plain owned data with no dependency on the wire crate:
//! `goat2-client-ffi` decodes `goat2_contracts::board` JSON and maps it onto them.
//!
//! Rules:
//! - **Events** are ordered by `seq` and deduplicated by `seq` and `eventId`. A new event must be the next sequence
//!   after the high water (`seq == high_water + 1`); a jump is a [BoardRejection::RevisionGap]. An older sequence the
//!   scope does not hold yet (a hole in the read window) is inserted in order. An event from another board or epoch,
//!   one before the viewer's `joinedAtSeq`, or a new event whose author's membership generation is older than the one
//!   the scope holds for that thread is refused. A refusal changes nothing: the caller resyncs with a fresh reset.
//! - **Snapshots**: a paginated read (`more`) applies only up to `nextAfterSeq`, so the rest shows up as a gap. A
//!   snapshot naming a viewer membership its member list lacks is refused, and so is a resync of an attached scope
//!   from a read older than what the scope applied ([BoardRejection::StaleSnapshot]). A resync keeps the receipts and
//!   answer markers the scope held (a board read carries neither); a snapshot may also pass receipts it already has.
//! - **Members** are kept per thread at the highest membership generation; an older generation is ignored, and a left
//!   membership never turns active again at the same generation. `system` events that record a join or a leave apply
//!   to the member list the same way. When the viewer's own membership moves to a later `joinedAtSeq`, held events
//!   below it are removed with their receipts and attention entries.
//! - **Receipts** only move forward (`posted -> queued -> accepted -> read -> resolved`); a receipt that would move
//!   back is ignored. Receipts are kept for held events only.
//! - **Attention** holds every unresolved `emergency`, `blocked`, `urgent` (any non-system event with the urgent flag)
//!   and `ask` event, grouped by `rootEventId`. An entry leaves only when a receipt for it reaches `resolved` or an
//!   `answer` replies to it; a `read` receipt never clears it. Unresolved attention events are never evicted.
//! - **Plan**: outcomes keep the plan's order, capped at [BOARD_MAX_OUTCOMES] (first id wins on a duplicate); only an
//!   outcome is re-sent when its plan fields, linked activity or assigned hosts change. An explicit outcome id
//!   takes precedence over channel grouping. A plan revision at or below the held one is ignored.
//! - **Channels**: each revision replaces the list. Counts cover held events and the viewer's read marker.
//!   Summary revisions may lead the list while a watch catches up.
//! - **Reading**: [BoardProjector::mark_read_up_to] moves `last_read_seq` forward only, never past the high water.
//!   `frozen_new_after_seq` is set once when the scope is first attached (to the last read sequence, when unread events
//!   exist) and stays put while the person reads, so the "new" divider does not move. A reset of an attached scope (a
//!   resync) keeps both; [BoardProjector::remove_scope] followed by a reset opens the board afresh.
//! - **Revisions**: every change that alters a scope raises its revision by one. [BoardProjector::drain] takes the
//!   revision the UI holds and returns the rows changed after it plus removed ids, or a full patch when that revision
//!   is 0, older than what the removal log still covers, or from an earlier attachment. One drainer per scope: a drain
//!   acknowledges `from_revision`, so removal entries at or below it are dropped. A patch is applied removals first,
//!   then upserts; receipts of a removed event go with it. A row that left and came back before the drain is sent as
//!   removed and as an upsert, so the UI drops what went with the old row.
//! - **Memory**: a scope holds at most about [BOARD_MAX_HELD_EVENTS] events (the oldest settled ones are evicted and
//!   reported as removed) and [BOARD_MAX_REMOVAL_LOG] removal entries. Resolution markers (an answer or a resolved
//!   receipt) outlive their event and the answer, across eviction and resync, so an event that loads again stays
//!   settled; past an eighth more than [BOARD_MAX_SETTLED_MARKERS], the oldest markers of events not held go first.
//!   [BoardProjector::remove_scope] frees everything.

mod patch;
mod scope;

use scope::ScopeState;
use std::collections::BTreeMap;
use std::fmt;

/// Most outcomes a plan carries (the wire contract's `BOARD_PLAN_MAX_OUTCOMES`).
pub const BOARD_MAX_OUTCOMES: usize = 64;
/// Events a scope keeps before it evicts the oldest settled ones (it evicts once it holds an eighth more).
pub const BOARD_MAX_HELD_EVENTS: usize = 2_048;
/// Removal entries a scope keeps for incremental patches; older ones force a full patch.
pub const BOARD_MAX_REMOVAL_LOG: usize = 8_192;
/// Resolution markers (an answer or a resolved receipt) a scope keeps for events it no longer holds; past an eighth
/// more, the oldest go first.
pub const BOARD_MAX_SETTLED_MARKERS: usize = 4_096;

/// Which board history a scope projects. A different epoch is a different scope.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BoardScopeKey {
    pub account_generation: u64,
    pub environment_id: String,
    pub machine_id: String,
    pub board_id: String,
    pub epoch: String,
}

/// What a board event is for. `Other` keeps a kind from a newer build.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BoardEventKind {
    Instruction,
    Ask,
    Answer,
    Progress,
    Done,
    Blocked,
    Emergency,
    DecisionRef,
    System,
    Other(String),
}

/// Who wrote an event, as the host authenticated it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BoardAuthor {
    Person,
    Member { member_id: String },
    System,
}

/// How a thread became a member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BoardMembershipOrigin {
    Owner,
    ImplicitChild,
    ExplicitJoin,
}

/// Which trust partition a membership belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoardTrustPartition {
    Personal,
    External,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardMemberStatus {
    Working,
    Waiting,
    Done,
    Muted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardOutcomeStatus {
    NeedsYou,
    Working,
    Done,
    Waiting,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BoardChannelRecord {
    pub name: String,
    pub topic: Option<String>,
    pub archived: bool,
    pub subscribers: Vec<String>,
    pub created_at: String,
    pub event_count: u64,
    pub unread_count: u64,
    pub attention_count: u64,
}

/// One thread's membership on a board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardMemberRecord {
    pub alias: Option<String>,
    pub host_name: Option<String>,
    pub channels: Vec<String>,
    pub status: Option<BoardMemberStatus>,
    pub muted: bool,
    pub last_post_seq: Option<u64>,
    pub member_id: String,
    pub thread_key: String,
    pub origin: BoardMembershipOrigin,
    pub membership_generation: u64,
    pub joined_at_seq: u64,
    pub active: bool,
    pub last_read_seq: u64,
    pub trust_partition: BoardTrustPartition,
}

/// The membership change a `system` event records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardSystemNote {
    MemberJoined {
        member: BoardMemberRecord,
    },
    MemberLeft {
        member_id: String,
        membership_generation: u64,
    },
    Tombstoned,
}

/// One board event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardEventRecord {
    pub channel: Option<String>,
    pub outcome_id: Option<String>,
    pub board_id: String,
    pub epoch: String,
    pub seq: u64,
    pub event_id: String,
    pub author: BoardAuthor,
    pub kind: BoardEventKind,
    pub text: String,
    pub to: Vec<String>,
    pub broadcast: bool,
    pub reply_to: Option<String>,
    pub root_event_id: String,
    pub hop: u32,
    pub membership_generation: u64,
    pub urgent: bool,
    pub attachment_ids: Vec<String>,
    /// Set when the text is untrusted data (its source); `None` for trusted text.
    pub untrusted_source: Option<String>,
    pub created_at: String,
    pub system: Option<BoardSystemNote>,
}

/// Where a delivery stands; the order is the only direction a receipt moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BoardDeliveryState {
    Posted,
    Queued,
    Accepted,
    Read,
    Resolved,
}

/// One recipient's delivery of one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardReceiptRecord {
    pub event_id: String,
    pub member_id: String,
    pub state: BoardDeliveryState,
    pub updated_at: String,
}

/// The board's declared goal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardGoalRecord {
    pub title: String,
    pub line: String,
}

/// One declared outcome as the plan lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardOutcomeRecord {
    pub channel: Option<String>,
    pub members: Vec<String>,
    pub id: String,
    pub text: String,
}

/// The board's plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardPlanRecord {
    pub board_id: String,
    pub revision: u64,
    pub goal: Option<BoardGoalRecord>,
    pub outcomes: Vec<BoardOutcomeRecord>,
    pub updated_at: Option<String>,
}

/// The board as a list row or header shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardSummaryRecord {
    pub channels_revision: u64,
    pub board_id: String,
    pub owner_thread_id: String,
    pub epoch: String,
    pub high_water: u64,
    pub retained_from_seq: u64,
    pub active_member_count: u32,
    pub plan_revision: u64,
    pub last_event_at: Option<String>,
    pub tombstoned: bool,
    pub read_only: bool,
}

/// What a scope starts from: one board read, plus what else the client fetched with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardSnapshot {
    pub channels: Vec<BoardChannelRecord>,
    pub board_id: String,
    pub epoch: String,
    /// The board's high water as the host reported it.
    pub high_water: u64,
    pub retained_from_seq: u64,
    /// Where the read stopped; with `more` set the scope has applied only up to here.
    pub next_after_seq: u64,
    /// More visible events follow `next_after_seq` (a paginated read).
    pub more: bool,
    pub events: Vec<BoardEventRecord>,
    /// `None` when the member list was not fetched.
    pub members: Option<Vec<BoardMemberRecord>>,
    pub plan: Option<BoardPlanRecord>,
    pub summary: Option<BoardSummaryRecord>,
    /// Receipts the client already holds (for example from its cache); kept for held events, forward only.
    pub receipts: Vec<BoardReceiptRecord>,
    /// The membership the viewer reads as, when it reads as a member thread (its `joinedAtSeq` bounds history).
    pub viewer_member_id: Option<String>,
    /// The viewer's read marker as the client last stored it.
    pub last_read_seq: u64,
}

/// One live change for a scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardUpdateInput {
    Channels {
        board_id: String,
        revision: u64,
        channels: Vec<BoardChannelRecord>,
    },
    Event(Box<BoardEventRecord>),
    Member(BoardMemberRecord),
    Receipt {
        board_id: String,
        receipt: BoardReceiptRecord,
    },
    Plan(BoardPlanRecord),
    Summary(BoardSummaryRecord),
}

/// One outcome in plan order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedBoardOutcome {
    pub channel: Option<String>,
    pub members: Vec<String>,
    pub status: BoardOutcomeStatus,
    pub latest_seq: Option<u64>,
    pub host_names: Vec<String>,
    pub id: String,
    pub text: String,
    pub index: u32,
}

/// Why an event needs someone; the declaration order is the priority (emergency first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BoardAttentionKind {
    Emergency,
    Blocked,
    Urgent,
    Ask,
}

/// One unresolved event in an attention group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedBoardAttentionEntry {
    pub event_id: String,
    pub seq: u64,
    pub kind: BoardAttentionKind,
    pub author: BoardAuthor,
}

/// The unresolved attention events of one conversation (`rootEventId`), oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedBoardAttention {
    pub root_event_id: String,
    pub highest: BoardAttentionKind,
    pub first_seq: u64,
    pub latest_seq: u64,
    pub entries: Vec<ProjectedBoardAttentionEntry>,
}

/// The scope header, sent whole in every patch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedBoardSummary {
    pub channels_revision: u64,
    pub revision: u64,
    pub board_id: String,
    pub epoch: String,
    pub owner_thread_id: Option<String>,
    /// The highest sequence the scope has applied.
    pub high_water_seq: u64,
    /// The highest sequence the host reported (a summary can run ahead of the events).
    pub known_high_water_seq: u64,
    pub retained_from_seq: u64,
    pub frozen_new_after_seq: Option<u64>,
    pub last_read_seq: u64,
    pub unread_count: u64,
    pub read_only: bool,
    pub tombstoned: bool,
    pub viewer_member_id: Option<String>,
    pub joined_at_seq: Option<u64>,
    pub membership_generation: u64,
    pub active_count: u32,
    pub plan_revision: Option<u64>,
    pub goal: Option<BoardGoalRecord>,
    pub last_event_at: Option<String>,
    pub held_event_count: u32,
    pub attention_count: u32,
}

/// What changed in a scope after `from_revision` (or everything, when `full`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardPatch {
    pub channels: Vec<BoardChannelRecord>,
    pub removed_channel_names: Vec<String>,
    pub scope: BoardScopeKey,
    /// 0 for a full patch.
    pub from_revision: u64,
    pub revision: u64,
    pub full: bool,
    pub summary: ProjectedBoardSummary,
    /// In plan order.
    pub outcomes: Vec<ProjectedBoardOutcome>,
    pub removed_outcome_ids: Vec<String>,
    /// Emergency groups first, then by first sequence.
    pub attention: Vec<ProjectedBoardAttention>,
    pub removed_attention_root_ids: Vec<String>,
    /// In sequence order.
    pub events: Vec<BoardEventRecord>,
    pub removed_event_ids: Vec<String>,
    pub receipts: Vec<BoardReceiptRecord>,
    /// Owner first, then by `joinedAtSeq` and member id.
    pub members: Vec<BoardMemberRecord>,
    pub removed_member_ids: Vec<String>,
}

impl BoardPatch {
    /// No row changed (the summary may still carry a new read marker or flag).
    pub fn has_no_rows(&self) -> bool {
        self.channels.is_empty()
            && self.removed_channel_names.is_empty()
            && self.outcomes.is_empty()
            && self.removed_outcome_ids.is_empty()
            && self.attention.is_empty()
            && self.removed_attention_root_ids.is_empty()
            && self.events.is_empty()
            && self.removed_event_ids.is_empty()
            && self.receipts.is_empty()
            && self.members.is_empty()
            && self.removed_member_ids.is_empty()
    }
}

/// Why an accepted update changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoardIgnoreReason {
    /// The scope already holds this sequence or event id.
    DuplicateEvent,
    /// A membership older than the one held for its thread.
    StaleMembership,
    /// A receipt that would move a delivery back (or not forward).
    RegressiveReceipt,
    /// A receipt for an event the scope does not hold.
    UnknownEventReceipt,
    /// A plan revision at or below the held one.
    StalePlan,
    /// The update matches what the scope holds.
    Unchanged,
}

/// What [BoardProjector::apply] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardApplyOutcome {
    Applied {
        revision: u64,
    },
    Ignored {
        revision: u64,
        reason: BoardIgnoreReason,
    },
}

impl BoardApplyOutcome {
    /// The scope revision after the call.
    pub fn revision(&self) -> u64 {
        match self {
            Self::Applied { revision } | Self::Ignored { revision, .. } => *revision,
        }
    }
}

/// Why an update or snapshot was refused. The scope is unchanged; the caller resyncs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardRejection {
    /// No [BoardProjector::reset] for this scope (or it was removed).
    ScopeNotAttached,
    /// The data names another board than the scope.
    BoardMismatch { expected: String, got: String },
    /// The data belongs to another epoch: resync from `afterSeq = 0` in the new epoch's scope.
    EpochMismatch { expected: String, got: String },
    /// A new event skipped sequences: resync from the high water.
    RevisionGap { expected: u64, got: u64 },
    /// A new event written under a membership generation older than the one held for its thread.
    StaleMembershipGeneration {
        member_id: String,
        current: u64,
        got: u64,
    },
    /// An event before the viewer's `joinedAtSeq`, which the viewer may not see.
    BeforeJoinedSeq { joined_at_seq: u64, seq: u64 },
    /// A resync from a read older than what the scope already applied.
    StaleSnapshot { held: u64, got: u64 },
    /// The snapshot names a viewer membership its member list does not hold.
    ViewerNotMember { member_id: String },
}

impl fmt::Display for BoardRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ScopeNotAttached => f.write_str("board scope is not attached"),
            Self::BoardMismatch { expected, got } => {
                write!(f, "board {got} does not match scope board {expected}")
            }
            Self::EpochMismatch { expected, got } => {
                write!(f, "epoch {got} does not match scope epoch {expected}")
            }
            Self::RevisionGap { expected, got } => {
                write!(
                    f,
                    "board event {got} skips past expected sequence {expected}"
                )
            }
            Self::StaleMembershipGeneration {
                member_id,
                current,
                got,
            } => write!(
                f,
                "member {member_id} wrote at generation {got}, below current {current}"
            ),
            Self::BeforeJoinedSeq { joined_at_seq, seq } => {
                write!(
                    f,
                    "board event {seq} is before joined sequence {joined_at_seq}"
                )
            }
            Self::StaleSnapshot { held, got } => {
                write!(f, "board read up to {got} is older than the applied {held}")
            }
            Self::ViewerNotMember { member_id } => {
                write!(f, "viewer membership {member_id} is not in the member list")
            }
        }
    }
}

impl std::error::Error for BoardRejection {}

/// How much one scope holds (for memory checks and diagnostics).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoardScopeStats {
    pub revision: u64,
    pub events: usize,
    pub receipts: usize,
    pub members: usize,
    pub outcomes: usize,
    pub attention_groups: usize,
    pub removal_log: usize,
}

/// Every attached board scope of one client. Pure and deterministic: no I/O, clocks or threads.
///
/// A new attachment starts above every revision this projector handed out before, so a UI revision from an
/// earlier attachment of the same key is never taken for a current one.
#[derive(Debug, Default)]
pub struct BoardProjector {
    scopes: BTreeMap<BoardScopeKey, ScopeState>,
    /// The highest revision any scope of this projector reached.
    issued_revision: u64,
}

impl BoardProjector {
    pub fn new() -> Self {
        Self::default()
    }

    fn note_revision(&mut self, revision: u64) {
        self.issued_revision = self.issued_revision.max(revision);
    }

    /// Attaches `scope` from `snapshot` (or resyncs an attached one) and returns the full patch.
    pub fn reset(
        &mut self,
        scope: &BoardScopeKey,
        snapshot: BoardSnapshot,
    ) -> Result<BoardPatch, BoardRejection> {
        let previous = self.scopes.get(scope);
        let state =
            ScopeState::from_snapshot(scope.clone(), snapshot, previous, self.issued_revision)?;
        let patch = state.full_patch();
        self.note_revision(state.revision());
        self.scopes.insert(scope.clone(), state);
        Ok(patch)
    }

    /// Applies one live change to an attached scope.
    pub fn apply(
        &mut self,
        scope: &BoardScopeKey,
        update: BoardUpdateInput,
    ) -> Result<BoardApplyOutcome, BoardRejection> {
        let outcome = self
            .scopes
            .get_mut(scope)
            .ok_or(BoardRejection::ScopeNotAttached)?
            .apply(update)?;
        self.note_revision(outcome.revision());
        Ok(outcome)
    }

    /// The rows changed after `from_revision`, or a full patch when that revision cannot be continued.
    /// `None` when the scope is not attached or nothing changed after `from_revision`.
    pub fn drain(&mut self, scope: &BoardScopeKey, from_revision: u64) -> Option<BoardPatch> {
        self.scopes.get_mut(scope)?.drain(from_revision)
    }

    /// Moves the viewer's read marker forward to `seq` (at most the high water). The "new" divider stays.
    /// `Ok(true)` when the marker moved.
    pub fn mark_read_up_to(
        &mut self,
        scope: &BoardScopeKey,
        seq: u64,
    ) -> Result<bool, BoardRejection> {
        let state = self
            .scopes
            .get_mut(scope)
            .ok_or(BoardRejection::ScopeNotAttached)?;
        let moved = state.mark_read_up_to(seq);
        let revision = state.revision();
        self.note_revision(revision);
        Ok(moved)
    }

    /// Drops a scope and everything it holds. `true` when it was attached.
    pub fn remove_scope(&mut self, scope: &BoardScopeKey) -> bool {
        self.scopes.remove(scope).is_some()
    }

    pub fn is_attached(&self, scope: &BoardScopeKey) -> bool {
        self.scopes.contains_key(scope)
    }

    pub fn scope_count(&self) -> usize {
        self.scopes.len()
    }

    /// The scope's current revision.
    pub fn revision(&self, scope: &BoardScopeKey) -> Option<u64> {
        self.scopes.get(scope).map(ScopeState::revision)
    }

    /// The scope header as the next patch would carry it.
    pub fn summary(&self, scope: &BoardScopeKey) -> Option<ProjectedBoardSummary> {
        self.scopes.get(scope).map(ScopeState::summary)
    }

    /// The whole scope as a full patch, without acknowledging anything.
    pub fn full_patch(&self, scope: &BoardScopeKey) -> Option<BoardPatch> {
        self.scopes.get(scope).map(ScopeState::full_patch)
    }

    pub fn stats(&self, scope: &BoardScopeKey) -> Option<BoardScopeStats> {
        self.scopes.get(scope).map(ScopeState::stats)
    }
}
