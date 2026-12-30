//! [BoardPatch] stream out, so the phone shows a board from the Rust SSOT and never re-derives it in JavaScript.
//! patches with [BoardProjector::drain]. The types here are plain owned data with no dependency on the wire crate:
//! `goat2-client-ffi` decodes `goat2_contracts::board` JSON and maps it onto them.
//! - **Events** are ordered by `seq` and deduplicated by `seq` and `eventId`. A new event must be the next sequence
//!   membership never turns active again at the same generation. `system` events that record a join or a leave apply
//!   `answer` replies to it; a `read` receipt never clears it. Unresolved attention events are never evicted.
//! - **Reading**: [BoardProjector::mark_read_up_to] moves `last_read_seq` forward only, never past the high water.

mod patch;
mod scope;

use scope::ScopeState;
use std::collections::BTreeMap;
use std::fmt;

/// Most outcomes a plan carries (the wire contract's `BOARD_PLAN_MAX_OUTCOMES`).
pub const BOARD_MAX_OUTCOMES: usize = 64;
pub const BOARD_MAX_HELD_EVENTS: usize = 2_048;
pub const BOARD_MAX_REMOVAL_LOG: usize = 8_192;
pub const BOARD_MAX_SETTLED_MARKERS: usize = 4_096;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BoardScopeKey {
    pub account_generation: u64,
    pub environment_id: String,
    pub machine_id: String,
    pub board_id: String,
    pub epoch: String,
}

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

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BoardAuthor {
    Person,
    Member { member_id: String },
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BoardMembershipOrigin {
    Owner,
    ImplicitChild,
    ExplicitJoin,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BoardDeliveryState {
    Posted,
    Queued,
    Accepted,
    Read,
    Resolved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardReceiptRecord {
    pub event_id: String,
    pub member_id: String,
    pub state: BoardDeliveryState,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardGoalRecord {
    pub title: String,
    pub line: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardOutcomeRecord {
    pub channel: Option<String>,
    pub members: Vec<String>,
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardPlanRecord {
    pub board_id: String,
    pub revision: u64,
    pub goal: Option<BoardGoalRecord>,
    pub outcomes: Vec<BoardOutcomeRecord>,
    pub updated_at: Option<String>,
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardSnapshot {
    pub channels: Vec<BoardChannelRecord>,
    pub board_id: String,
    pub epoch: String,
    pub high_water: u64,
    pub retained_from_seq: u64,
    pub next_after_seq: u64,
    pub more: bool,
    pub events: Vec<BoardEventRecord>,
    pub members: Option<Vec<BoardMemberRecord>>,
    pub plan: Option<BoardPlanRecord>,
    pub summary: Option<BoardSummaryRecord>,
    pub receipts: Vec<BoardReceiptRecord>,
    pub viewer_member_id: Option<String>,
    pub last_read_seq: u64,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BoardAttentionKind {
    Emergency,
    Blocked,
    Urgent,
    Ask,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedBoardAttentionEntry {
    pub event_id: String,
    pub seq: u64,
    pub kind: BoardAttentionKind,
    pub author: BoardAuthor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedBoardAttention {
    pub root_event_id: String,
    pub highest: BoardAttentionKind,
    pub first_seq: u64,
    pub latest_seq: u64,
    pub entries: Vec<ProjectedBoardAttentionEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedBoardSummary {
    pub channels_revision: u64,
    pub revision: u64,
    pub board_id: String,
    pub epoch: String,
    pub owner_thread_id: Option<String>,
    pub high_water_seq: u64,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardPatch {
    pub channels: Vec<BoardChannelRecord>,
    pub removed_channel_names: Vec<String>,
    pub scope: BoardScopeKey,
    pub from_revision: u64,
    pub revision: u64,
    pub full: bool,
    pub summary: ProjectedBoardSummary,
    pub outcomes: Vec<ProjectedBoardOutcome>,
    pub removed_outcome_ids: Vec<String>,
    pub attention: Vec<ProjectedBoardAttention>,
    pub removed_attention_root_ids: Vec<String>,
    pub events: Vec<BoardEventRecord>,
    pub removed_event_ids: Vec<String>,
    pub receipts: Vec<BoardReceiptRecord>,
    pub members: Vec<BoardMemberRecord>,
    pub removed_member_ids: Vec<String>,
}

impl BoardPatch {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoardIgnoreReason {
    DuplicateEvent,
    StaleMembership,
    RegressiveReceipt,
    UnknownEventReceipt,
    StalePlan,
    Unchanged,
}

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
    pub fn revision(&self) -> u64 {
        match self {
            Self::Applied { revision } | Self::Ignored { revision, .. } => *revision,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardRejection {
    ScopeNotAttached,
    BoardMismatch {
        expected: String,
        got: String,
    },
    EpochMismatch {
        expected: String,
        got: String,
    },
    RevisionGap {
        expected: u64,
        got: u64,
    },
    StaleMembershipGeneration {
        member_id: String,
        current: u64,
        got: u64,
    },
    BeforeJoinedSeq {
        joined_at_seq: u64,
        seq: u64,
    },
    StaleSnapshot {
        held: u64,
        got: u64,
    },
    ViewerNotMember {
        member_id: String,
    },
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

/// earlier attachment of the same key is never taken for a current one.
#[derive(Debug, Default)]
pub struct BoardProjector {
    scopes: BTreeMap<BoardScopeKey, ScopeState>,
    issued_revision: u64,
}

impl BoardProjector {
    pub fn new() -> Self {
        Self::default()
    }

    fn note_revision(&mut self, revision: u64) {
        self.issued_revision = self.issued_revision.max(revision);
    }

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

    pub fn drain(&mut self, scope: &BoardScopeKey, from_revision: u64) -> Option<BoardPatch> {
        self.scopes.get_mut(scope)?.drain(from_revision)
    }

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

    pub fn remove_scope(&mut self, scope: &BoardScopeKey) -> bool {
        self.scopes.remove(scope).is_some()
    }

    pub fn is_attached(&self, scope: &BoardScopeKey) -> bool {
        self.scopes.contains_key(scope)
    }

    pub fn scope_count(&self) -> usize {
        self.scopes.len()
    }

    pub fn revision(&self, scope: &BoardScopeKey) -> Option<u64> {
        self.scopes.get(scope).map(ScopeState::revision)
    }

    pub fn summary(&self, scope: &BoardScopeKey) -> Option<ProjectedBoardSummary> {
        self.scopes.get(scope).map(ScopeState::summary)
    }

    pub fn full_patch(&self, scope: &BoardScopeKey) -> Option<BoardPatch> {
        self.scopes.get(scope).map(ScopeState::full_patch)
    }

    pub fn stats(&self, scope: &BoardScopeKey) -> Option<BoardScopeStats> {
        self.scopes.get(scope).map(ScopeState::stats)
    }
}
