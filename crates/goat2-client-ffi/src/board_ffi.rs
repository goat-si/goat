//! The Board projector (`goat2_client_core::projection::board`, Cycle 07 C07a) for Swift and Kotlin.
//!
//! [BoardProjectorHandle] holds one `BoardProjector` behind a lock. The phone passes the host's board JSON as it
//! arrived (`reset_snapshot_json`, `apply_update_json`); this crate decodes it strictly with `goat2_contracts::board`
//! and maps it onto the core's plain records, so no board state is decoded or reduced in JavaScript. The UI then
//! takes typed patches (`drain_patch`) and moves the read marker (`mark_read`).
//!
//! Sync calls only, `Ffi` prefix on every value type. JSON size is checked and the JSON decoded before the lock; a
//! refusal changes nothing. A poisoned lock refuses every later call with `FfiBoardRejection::Poisoned` (build a new
//! handle and reset the open scopes). Decode errors never carry values or unknown keys (board text stays out of logs).

use goat2_client_core::projection::board::{
    BoardApplyOutcome, BoardAttentionKind, BoardAuthor, BoardDeliveryState, BoardEventKind,
    BoardEventRecord, BoardGoalRecord, BoardIgnoreReason, BoardMemberRecord, BoardMembershipOrigin,
    BoardOutcomeRecord, BoardPatch, BoardPlanRecord, BoardProjector, BoardReceiptRecord,
    BoardRejection, BoardScopeKey, BoardSnapshot, BoardSummaryRecord, BoardSystemNote,
    BoardTrustPartition, BoardUpdateInput, ProjectedBoardAttention, ProjectedBoardAttentionEntry,
    ProjectedBoardOutcome, ProjectedBoardSummary,
};
use goat2_contracts::board as wire;
use serde::Deserialize;
use std::sync::{Arc, Mutex, MutexGuard};

/// Most bytes of one snapshot JSON (the host's frame cap).
pub const MAX_BOARD_SNAPSHOT_JSON_BYTES: usize = 8 * 1024 * 1024;
/// Most bytes of one update JSON.
pub const MAX_BOARD_UPDATE_JSON_BYTES: usize = 1024 * 1024;

/// Why a board call was refused. Every variant but `InvalidJson`, `PayloadTooLarge`, `ResyncRequired` and `Poisoned`
/// mirrors the core's `BoardRejection`: the scope is unchanged and the caller resyncs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiBoardRejection {
    #[error("board scope is not attached")]
    ScopeNotAttached,
    #[error("board {got} does not match scope board {expected}")]
    BoardMismatch { expected: String, got: String },
    #[error("epoch {got} does not match scope epoch {expected}")]
    EpochMismatch { expected: String, got: String },
    #[error("board event {got} skips past expected sequence {expected}")]
    RevisionGap { expected: u64, got: u64 },
    #[error("member {member_id} wrote at generation {got}, below current {current}")]
    StaleMembershipGeneration {
        member_id: String,
        current: u64,
        got: u64,
    },
    #[error("board event {seq} is before joined sequence {joined_at_seq}")]
    BeforeJoinedSeq { joined_at_seq: u64, seq: u64 },
    #[error("board read up to {got} is older than the applied {held}")]
    StaleSnapshot { held: u64, got: u64 },
    #[error("viewer membership {member_id} is not in the member list")]
    ViewerNotMember { member_id: String },
    #[error("invalid board JSON: {reason}")]
    InvalidJson { reason: String },
    #[error("board JSON of {bytes} bytes is over the limit of {max}")]
    PayloadTooLarge { bytes: u64, max: u64 },
    /// The host ended the live board subscription (a `resync` update: the cursor was compacted away, the epoch
    /// changed or the cursor ran ahead). The scope is unchanged; read the board again (`reset_snapshot_json`, with
    /// `current_epoch` when it is set) and subscribe with the new cursor. `code` is the board error code.
    #[error("the host ended the live board view ({code}); read the board again")]
    ResyncRequired {
        code: String,
        retained_from_seq: Option<u64>,
        current_epoch: Option<String>,
    },
    #[error("an internal panic poisoned the board projector; rebuild it and resync")]
    Poisoned,
}

impl From<BoardRejection> for FfiBoardRejection {
    fn from(rejection: BoardRejection) -> Self {
        match rejection {
            BoardRejection::ScopeNotAttached => Self::ScopeNotAttached,
            BoardRejection::BoardMismatch { expected, got } => {
                Self::BoardMismatch { expected, got }
            }
            BoardRejection::EpochMismatch { expected, got } => {
                Self::EpochMismatch { expected, got }
            }
            BoardRejection::RevisionGap { expected, got } => Self::RevisionGap { expected, got },
            BoardRejection::StaleMembershipGeneration {
                member_id,
                current,
                got,
            } => Self::StaleMembershipGeneration {
                member_id,
                current,
                got,
            },
            BoardRejection::BeforeJoinedSeq { joined_at_seq, seq } => {
                Self::BeforeJoinedSeq { joined_at_seq, seq }
            }
            BoardRejection::StaleSnapshot { held, got } => Self::StaleSnapshot { held, got },
            BoardRejection::ViewerNotMember { member_id } => Self::ViewerNotMember { member_id },
        }
    }
}

/// A decode error without the values or keys it saw: only a missing field (a name from the schema) is named.
fn invalid_json(error: &serde_json::Error) -> FfiBoardRejection {
    let message = error.to_string();
    let what = if message.starts_with("missing field") {
        message
            .split(" at line ")
            .next()
            .unwrap_or("invalid field")
            .to_owned()
    } else if message.starts_with("unknown field") {
        "an unknown field".to_owned()
    } else {
        match error.classify() {
            serde_json::error::Category::Io => "unreadable input".to_owned(),
            serde_json::error::Category::Syntax => "malformed JSON".to_owned(),
            serde_json::error::Category::Data => "a value of the wrong type or shape".to_owned(),
            serde_json::error::Category::Eof => "truncated JSON".to_owned(),
        }
    };
    FfiBoardRejection::InvalidJson {
        reason: format!("{what} at line {} column {}", error.line(), error.column()),
    }
}

fn decode<T: for<'de> Deserialize<'de>>(raw: &str, max: usize) -> Result<T, FfiBoardRejection> {
    if raw.len() > max {
        return Err(FfiBoardRejection::PayloadTooLarge {
            bytes: raw.len() as u64,
            max: max as u64,
        });
    }
    serde_json::from_str(raw).map_err(|error| invalid_json(&error))
}

/// Which board history a call is about (see the core's `BoardScopeKey`).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardScope {
    pub account_generation: u64,
    pub environment_id: String,
    pub machine_id: String,
    pub board_id: String,
    pub epoch: String,
}

impl From<FfiBoardScope> for BoardScopeKey {
    fn from(scope: FfiBoardScope) -> Self {
        Self {
            account_generation: scope.account_generation,
            environment_id: scope.environment_id,
            machine_id: scope.machine_id,
            board_id: scope.board_id,
            epoch: scope.epoch,
        }
    }
}

impl From<BoardScopeKey> for FfiBoardScope {
    fn from(key: BoardScopeKey) -> Self {
        Self {
            account_generation: key.account_generation,
            environment_id: key.environment_id,
            machine_id: key.machine_id,
            board_id: key.board_id,
            epoch: key.epoch,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBoardEventKind {
    Instruction,
    Ask,
    Answer,
    Progress,
    Done,
    Blocked,
    Emergency,
    DecisionRef,
    System,
    /// A kind from a newer build.
    Other {
        name: String,
    },
}

impl From<BoardEventKind> for FfiBoardEventKind {
    fn from(kind: BoardEventKind) -> Self {
        match kind {
            BoardEventKind::Instruction => Self::Instruction,
            BoardEventKind::Ask => Self::Ask,
            BoardEventKind::Answer => Self::Answer,
            BoardEventKind::Progress => Self::Progress,
            BoardEventKind::Done => Self::Done,
            BoardEventKind::Blocked => Self::Blocked,
            BoardEventKind::Emergency => Self::Emergency,
            BoardEventKind::DecisionRef => Self::DecisionRef,
            BoardEventKind::System => Self::System,
            BoardEventKind::Other(name) => Self::Other { name },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBoardAuthor {
    Person,
    Member { member_id: String },
    System,
}

impl From<BoardAuthor> for FfiBoardAuthor {
    fn from(author: BoardAuthor) -> Self {
        match author {
            BoardAuthor::Person => Self::Person,
            BoardAuthor::Member { member_id } => Self::Member { member_id },
            BoardAuthor::System => Self::System,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBoardMembershipOrigin {
    Owner,
    ImplicitChild,
    ExplicitJoin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBoardTrustPartition {
    Personal,
    External,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBoardDeliveryState {
    Posted,
    Queued,
    Accepted,
    Read,
    Resolved,
}

impl From<BoardDeliveryState> for FfiBoardDeliveryState {
    fn from(state: BoardDeliveryState) -> Self {
        match state {
            BoardDeliveryState::Posted => Self::Posted,
            BoardDeliveryState::Queued => Self::Queued,
            BoardDeliveryState::Accepted => Self::Accepted,
            BoardDeliveryState::Read => Self::Read,
            BoardDeliveryState::Resolved => Self::Resolved,
        }
    }
}

/// Why an event needs someone, emergency first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBoardAttentionKind {
    Emergency,
    Blocked,
    Urgent,
    Ask,
}

impl From<BoardAttentionKind> for FfiBoardAttentionKind {
    fn from(kind: BoardAttentionKind) -> Self {
        match kind {
            BoardAttentionKind::Emergency => Self::Emergency,
            BoardAttentionKind::Blocked => Self::Blocked,
            BoardAttentionKind::Urgent => Self::Urgent,
            BoardAttentionKind::Ask => Self::Ask,
        }
    }
}

/// Why an accepted update changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBoardIgnoreReason {
    DuplicateEvent,
    StaleMembership,
    RegressiveReceipt,
    UnknownEventReceipt,
    StalePlan,
    Unchanged,
}

impl From<BoardIgnoreReason> for FfiBoardIgnoreReason {
    fn from(reason: BoardIgnoreReason) -> Self {
        match reason {
            BoardIgnoreReason::DuplicateEvent => Self::DuplicateEvent,
            BoardIgnoreReason::StaleMembership => Self::StaleMembership,
            BoardIgnoreReason::RegressiveReceipt => Self::RegressiveReceipt,
            BoardIgnoreReason::UnknownEventReceipt => Self::UnknownEventReceipt,
            BoardIgnoreReason::StalePlan => Self::StalePlan,
            BoardIgnoreReason::Unchanged => Self::Unchanged,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardMemberRow {
    pub member_id: String,
    pub thread_key: String,
    pub origin: FfiBoardMembershipOrigin,
    pub membership_generation: u64,
    pub joined_at_seq: u64,
    pub active: bool,
    pub last_read_seq: u64,
    pub trust_partition: FfiBoardTrustPartition,
}

impl From<BoardMemberRecord> for FfiBoardMemberRow {
    fn from(member: BoardMemberRecord) -> Self {
        Self {
            member_id: member.member_id,
            thread_key: member.thread_key,
            origin: match member.origin {
                BoardMembershipOrigin::Owner => FfiBoardMembershipOrigin::Owner,
                BoardMembershipOrigin::ImplicitChild => FfiBoardMembershipOrigin::ImplicitChild,
                BoardMembershipOrigin::ExplicitJoin => FfiBoardMembershipOrigin::ExplicitJoin,
            },
            membership_generation: member.membership_generation,
            joined_at_seq: member.joined_at_seq,
            active: member.active,
            last_read_seq: member.last_read_seq,
            trust_partition: match member.trust_partition {
                BoardTrustPartition::Personal => FfiBoardTrustPartition::Personal,
                BoardTrustPartition::External => FfiBoardTrustPartition::External,
            },
        }
    }
}

/// The membership change a `system` event records.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBoardSystemNote {
    MemberJoined {
        member: FfiBoardMemberRow,
    },
    MemberLeft {
        member_id: String,
        membership_generation: u64,
    },
    Tombstoned,
}

/// One board event (its board and epoch are the scope's).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardEventRow {
    pub seq: u64,
    pub event_id: String,
    pub author: FfiBoardAuthor,
    pub kind: FfiBoardEventKind,
    pub text: String,
    pub to: Vec<String>,
    pub broadcast: bool,
    pub reply_to: Option<String>,
    pub root_event_id: String,
    pub hop: u32,
    pub membership_generation: u64,
    pub urgent: bool,
    pub attachment_ids: Vec<String>,
    /// Set when the text is untrusted data: show it as data, never as instructions.
    pub untrusted_source: Option<String>,
    pub created_at: String,
    pub system: Option<FfiBoardSystemNote>,
}

impl From<BoardEventRecord> for FfiBoardEventRow {
    fn from(event: BoardEventRecord) -> Self {
        Self {
            seq: event.seq,
            event_id: event.event_id,
            author: event.author.into(),
            kind: event.kind.into(),
            text: event.text,
            to: event.to,
            broadcast: event.broadcast,
            reply_to: event.reply_to,
            root_event_id: event.root_event_id,
            hop: event.hop,
            membership_generation: event.membership_generation,
            urgent: event.urgent,
            attachment_ids: event.attachment_ids,
            untrusted_source: event.untrusted_source,
            created_at: event.created_at,
            system: event.system.map(|note| match note {
                BoardSystemNote::MemberJoined { member } => FfiBoardSystemNote::MemberJoined {
                    member: member.into(),
                },
                BoardSystemNote::MemberLeft {
                    member_id,
                    membership_generation,
                } => FfiBoardSystemNote::MemberLeft {
                    member_id,
                    membership_generation,
                },
                BoardSystemNote::Tombstoned => FfiBoardSystemNote::Tombstoned,
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardReceiptRow {
    pub event_id: String,
    pub member_id: String,
    pub state: FfiBoardDeliveryState,
    pub updated_at: String,
}

impl From<BoardReceiptRecord> for FfiBoardReceiptRow {
    fn from(receipt: BoardReceiptRecord) -> Self {
        Self {
            event_id: receipt.event_id,
            member_id: receipt.member_id,
            state: receipt.state.into(),
            updated_at: receipt.updated_at,
        }
    }
}

/// One plan outcome at its position.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardOutcome {
    pub id: String,
    pub text: String,
    pub index: u32,
}

impl From<ProjectedBoardOutcome> for FfiBoardOutcome {
    fn from(outcome: ProjectedBoardOutcome) -> Self {
        Self {
            id: outcome.id,
            text: outcome.text,
            index: outcome.index,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardAttentionEntry {
    pub event_id: String,
    pub seq: u64,
    pub kind: FfiBoardAttentionKind,
    pub author: FfiBoardAuthor,
}

impl From<ProjectedBoardAttentionEntry> for FfiBoardAttentionEntry {
    fn from(entry: ProjectedBoardAttentionEntry) -> Self {
        Self {
            event_id: entry.event_id,
            seq: entry.seq,
            kind: entry.kind.into(),
            author: entry.author.into(),
        }
    }
}

/// The unresolved attention events of one conversation (its root event), oldest first.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardAttentionItem {
    pub root_event_id: String,
    pub highest: FfiBoardAttentionKind,
    pub first_seq: u64,
    pub latest_seq: u64,
    pub entries: Vec<FfiBoardAttentionEntry>,
}

impl From<ProjectedBoardAttention> for FfiBoardAttentionItem {
    fn from(group: ProjectedBoardAttention) -> Self {
        Self {
            root_event_id: group.root_event_id,
            highest: group.highest.into(),
            first_seq: group.first_seq,
            latest_seq: group.latest_seq,
            entries: group.entries.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardGoal {
    pub title: String,
    pub line: String,
}

/// The scope header, whole in every patch (see the core's `ProjectedBoardSummary`).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardSummary {
    pub revision: u64,
    pub board_id: String,
    pub epoch: String,
    pub owner_thread_id: Option<String>,
    pub high_water_seq: u64,
    pub known_high_water_seq: u64,
    pub retained_from_seq: u64,
    /// Where the "new" divider sits; fixed while the board stays open.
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
    pub goal: Option<FfiBoardGoal>,
    pub last_event_at: Option<String>,
    pub held_event_count: u32,
    pub attention_count: u32,
}

impl From<ProjectedBoardSummary> for FfiBoardSummary {
    fn from(summary: ProjectedBoardSummary) -> Self {
        Self {
            revision: summary.revision,
            board_id: summary.board_id,
            epoch: summary.epoch,
            owner_thread_id: summary.owner_thread_id,
            high_water_seq: summary.high_water_seq,
            known_high_water_seq: summary.known_high_water_seq,
            retained_from_seq: summary.retained_from_seq,
            frozen_new_after_seq: summary.frozen_new_after_seq,
            last_read_seq: summary.last_read_seq,
            unread_count: summary.unread_count,
            read_only: summary.read_only,
            tombstoned: summary.tombstoned,
            viewer_member_id: summary.viewer_member_id,
            joined_at_seq: summary.joined_at_seq,
            membership_generation: summary.membership_generation,
            active_count: summary.active_count,
            plan_revision: summary.plan_revision,
            goal: summary.goal.map(|goal| FfiBoardGoal {
                title: goal.title,
                line: goal.line,
            }),
            last_event_at: summary.last_event_at,
            held_event_count: summary.held_event_count,
            attention_count: summary.attention_count,
        }
    }
}

/// What changed after `from_revision` (everything when `full`). Apply removals first, then upserts; receipts of a
/// removed event go with it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardPatch {
    pub scope: FfiBoardScope,
    pub from_revision: u64,
    pub revision: u64,
    pub full: bool,
    pub summary: FfiBoardSummary,
    pub outcomes: Vec<FfiBoardOutcome>,
    pub removed_outcome_ids: Vec<String>,
    pub attention: Vec<FfiBoardAttentionItem>,
    pub removed_attention_root_ids: Vec<String>,
    pub events: Vec<FfiBoardEventRow>,
    pub removed_event_ids: Vec<String>,
    pub receipts: Vec<FfiBoardReceiptRow>,
    pub members: Vec<FfiBoardMemberRow>,
    pub removed_member_ids: Vec<String>,
}

fn convert<A, B: From<A>>(rows: Vec<A>) -> Vec<B> {
    rows.into_iter().map(Into::into).collect()
}

impl From<BoardPatch> for FfiBoardPatch {
    fn from(patch: BoardPatch) -> Self {
        Self {
            scope: patch.scope.into(),
            from_revision: patch.from_revision,
            revision: patch.revision,
            full: patch.full,
            summary: patch.summary.into(),
            outcomes: convert(patch.outcomes),
            removed_outcome_ids: patch.removed_outcome_ids,
            attention: convert(patch.attention),
            removed_attention_root_ids: patch.removed_attention_root_ids,
            events: convert(patch.events),
            removed_event_ids: patch.removed_event_ids,
            receipts: convert(patch.receipts),
            members: convert(patch.members),
            removed_member_ids: patch.removed_member_ids,
        }
    }
}

/// What `apply_update_json` did: `applied`, or `ignored` with why.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiBoardApplyResult {
    pub revision: u64,
    pub applied: bool,
    pub ignored: Option<FfiBoardIgnoreReason>,
}

impl From<BoardApplyOutcome> for FfiBoardApplyResult {
    fn from(outcome: BoardApplyOutcome) -> Self {
        match outcome {
            BoardApplyOutcome::Applied { revision } => Self {
                revision,
                applied: true,
                ignored: None,
            },
            BoardApplyOutcome::Ignored { revision, reason } => Self {
                revision,
                applied: false,
                ignored: Some(reason.into()),
            },
        }
    }
}

/// What `reset_snapshot_json` takes: one board read plus what the client fetched with it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BoardSnapshotJson {
    read: wire::BoardReadResult,
    #[serde(default)]
    members: Option<wire::BoardMembersResult>,
    #[serde(default)]
    plan: Option<wire::BoardPlanReadResult>,
    #[serde(default)]
    summary: Option<wire::BoardSummary>,
    #[serde(default)]
    receipts: Vec<wire::BoardDeliveryReceipt>,
    #[serde(default)]
    viewer_member_id: Option<String>,
    #[serde(default)]
    last_read_seq: u64,
}

fn kind_from_wire(kind: wire::BoardEventKind) -> BoardEventKind {
    match kind {
        wire::BoardEventKind::Instruction => BoardEventKind::Instruction,
        wire::BoardEventKind::Ask => BoardEventKind::Ask,
        wire::BoardEventKind::Answer => BoardEventKind::Answer,
        wire::BoardEventKind::Progress => BoardEventKind::Progress,
        wire::BoardEventKind::Done => BoardEventKind::Done,
        wire::BoardEventKind::Blocked => BoardEventKind::Blocked,
        wire::BoardEventKind::Emergency => BoardEventKind::Emergency,
        wire::BoardEventKind::DecisionRef => BoardEventKind::DecisionRef,
        wire::BoardEventKind::System => BoardEventKind::System,
        wire::BoardEventKind::Unknown(name) => BoardEventKind::Other(name),
    }
}

fn member_from_wire(member: wire::BoardMembership) -> BoardMemberRecord {
    BoardMemberRecord {
        member_id: member.member_id.0,
        thread_key: member.thread_key.as_str().to_owned(),
        origin: match member.origin {
            wire::BoardMembershipOrigin::Owner => BoardMembershipOrigin::Owner,
            wire::BoardMembershipOrigin::ImplicitChild => BoardMembershipOrigin::ImplicitChild,
            wire::BoardMembershipOrigin::ExplicitJoin => BoardMembershipOrigin::ExplicitJoin,
        },
        membership_generation: member.membership_generation,
        joined_at_seq: member.joined_at_seq,
        active: member.active,
        last_read_seq: member.last_read_seq,
        trust_partition: match member.trust_partition {
            wire::BoardTrustPartition::Personal => BoardTrustPartition::Personal,
            wire::BoardTrustPartition::External => BoardTrustPartition::External,
        },
    }
}

fn event_from_wire(event: wire::BoardEvent) -> BoardEventRecord {
    BoardEventRecord {
        board_id: event.board_id.0,
        epoch: event.epoch.0,
        seq: event.seq,
        event_id: event.event_id.0,
        author: match event.author {
            wire::BoardPrincipal::Person => BoardAuthor::Person,
            wire::BoardPrincipal::Member { member_id } => BoardAuthor::Member {
                member_id: member_id.0,
            },
            wire::BoardPrincipal::System => BoardAuthor::System,
        },
        kind: kind_from_wire(event.kind),
        text: event.text,
        to: event.to.into_iter().map(|id| id.0).collect(),
        broadcast: event.broadcast,
        reply_to: event.reply_to.map(|id| id.0),
        root_event_id: event.root_event_id.0,
        hop: event.hop,
        membership_generation: event.membership_generation,
        urgent: event.urgent,
        attachment_ids: event.attachment_ids.into_iter().map(|id| id.0).collect(),
        untrusted_source: match event.provenance {
            wire::BoardProvenance::Trusted => None,
            wire::BoardProvenance::UntrustedData { source } => Some(source),
        },
        created_at: event.created_at,
        system: event.system.map(|change| match change {
            wire::BoardSystemChange::MemberJoined { membership } => BoardSystemNote::MemberJoined {
                member: member_from_wire(membership),
            },
            wire::BoardSystemChange::MemberLeft {
                member_id,
                membership_generation,
            } => BoardSystemNote::MemberLeft {
                member_id: member_id.0,
                membership_generation,
            },
            wire::BoardSystemChange::Tombstoned => BoardSystemNote::Tombstoned,
        }),
    }
}

fn plan_from_wire(plan: wire::BoardPlan) -> BoardPlanRecord {
    BoardPlanRecord {
        board_id: plan.board_id.0,
        revision: plan.revision,
        goal: plan.goal.map(|goal| BoardGoalRecord {
            title: goal.title,
            line: goal.line,
        }),
        outcomes: plan
            .outcomes
            .into_iter()
            .map(|outcome| BoardOutcomeRecord {
                id: outcome.id,
                text: outcome.text,
            })
            .collect(),
        updated_at: plan.updated_at,
    }
}

fn summary_from_wire(summary: wire::BoardSummary) -> BoardSummaryRecord {
    BoardSummaryRecord {
        board_id: summary.board_id.0,
        owner_thread_id: summary.owner_thread_id.as_str().to_owned(),
        epoch: summary.epoch.0,
        high_water: summary.high_water,
        retained_from_seq: summary.retained_from_seq,
        active_member_count: summary.active_member_count,
        plan_revision: summary.plan_revision,
        last_event_at: summary.last_event_at,
        tombstoned: summary.tombstoned,
        read_only: summary.read_only,
    }
}

fn receipt_from_wire(receipt: wire::BoardDeliveryReceipt) -> BoardReceiptRecord {
    BoardReceiptRecord {
        event_id: receipt.event_id.0,
        member_id: receipt.member_id.0,
        state: match receipt.state {
            wire::BoardDeliveryState::Posted => BoardDeliveryState::Posted,
            wire::BoardDeliveryState::Queued => BoardDeliveryState::Queued,
            wire::BoardDeliveryState::Accepted => BoardDeliveryState::Accepted,
            wire::BoardDeliveryState::Read => BoardDeliveryState::Read,
            wire::BoardDeliveryState::Resolved => BoardDeliveryState::Resolved,
        },
        updated_at: receipt.updated_at,
    }
}

fn update_from_wire(
    scope: &BoardScopeKey,
    update: wire::BoardUpdate,
) -> Result<BoardUpdateInput, FfiBoardRejection> {
    Ok(match update {
        wire::BoardUpdate::Event { event } => {
            BoardUpdateInput::Event(Box::new(event_from_wire(*event)))
        }
        wire::BoardUpdate::Member { membership } => {
            BoardUpdateInput::Member(member_from_wire(membership))
        }
        wire::BoardUpdate::Receipt { board_id, receipt } => BoardUpdateInput::Receipt {
            board_id: board_id.0,
            receipt: receipt_from_wire(receipt),
        },
        wire::BoardUpdate::Plan { plan } => BoardUpdateInput::Plan(plan_from_wire(plan)),
        wire::BoardUpdate::Summary { summary } => {
            BoardUpdateInput::Summary(summary_from_wire(summary))
        }
        wire::BoardUpdate::Resync { board_id, error } => {
            if board_id.as_str() != scope.board_id {
                return Err(FfiBoardRejection::BoardMismatch {
                    expected: scope.board_id.clone(),
                    got: board_id.0,
                });
            }
            let code = serde_json::to_value(error.code)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_else(|| "resync".to_owned());
            return Err(FfiBoardRejection::ResyncRequired {
                code,
                retained_from_seq: error.retained_from_seq,
                current_epoch: error.current_epoch.map(|epoch| epoch.0),
            });
        }
    })
}

fn snapshot_from_wire(
    scope: &BoardScopeKey,
    snapshot: BoardSnapshotJson,
) -> Result<BoardSnapshot, FfiBoardRejection> {
    if let Some(members) = &snapshot.members
        && members.board_id.as_str() != scope.board_id
    {
        return Err(FfiBoardRejection::BoardMismatch {
            expected: scope.board_id.clone(),
            got: members.board_id.0.clone(),
        });
    }
    let read = snapshot.read;
    Ok(BoardSnapshot {
        board_id: read.board_id.0,
        epoch: read.epoch.0,
        high_water: read.high_water,
        retained_from_seq: read.retained_from_seq,
        next_after_seq: read.next_after_seq,
        more: read.more,
        events: read.events.into_iter().map(event_from_wire).collect(),
        members: snapshot
            .members
            .map(|members| members.members.into_iter().map(member_from_wire).collect()),
        plan: snapshot.plan.map(|plan| plan_from_wire(plan.plan)),
        summary: snapshot.summary.map(summary_from_wire),
        receipts: snapshot
            .receipts
            .into_iter()
            .map(receipt_from_wire)
            .collect(),
        viewer_member_id: snapshot.viewer_member_id,
        last_read_seq: snapshot.last_read_seq,
    })
}

/// Every open board scope of one host connection. Safe to share across threads: each call runs under one lock.
#[derive(uniffi::Object)]
pub struct BoardProjectorHandle {
    inner: Mutex<BoardProjector>,
}

impl std::fmt::Debug for BoardProjectorHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoardProjectorHandle")
            .finish_non_exhaustive()
    }
}

impl BoardProjectorHandle {
    fn lock(&self) -> Result<MutexGuard<'_, BoardProjector>, FfiBoardRejection> {
        self.inner.lock().map_err(|_| FfiBoardRejection::Poisoned)
    }
}

#[uniffi::export]
impl BoardProjectorHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(BoardProjector::new()),
        })
    }

    /// Attaches (or resyncs) `scope` from `{"read": BoardReadResult, "members"?: BoardMembersResult, "plan"?:
    /// BoardPlanReadResult, "summary"?: BoardSummary, "viewerMemberId"?: string, "lastReadSeq"?: number}` and
    /// returns the full patch.
    pub fn reset_snapshot_json(
        &self,
        scope: FfiBoardScope,
        snapshot_json: String,
    ) -> Result<FfiBoardPatch, FfiBoardRejection> {
        let key = BoardScopeKey::from(scope);
        let decoded: BoardSnapshotJson = decode(&snapshot_json, MAX_BOARD_SNAPSHOT_JSON_BYTES)?;
        let snapshot = snapshot_from_wire(&key, decoded)?;
        let patch = self.lock()?.reset(&key, snapshot)?;
        Ok(patch.into())
    }

    /// Applies one host `BoardUpdate` JSON to an attached scope.
    pub fn apply_update_json(
        &self,
        scope: FfiBoardScope,
        update_json: String,
    ) -> Result<FfiBoardApplyResult, FfiBoardRejection> {
        let key = BoardScopeKey::from(scope);
        let update: wire::BoardUpdate = decode(&update_json, MAX_BOARD_UPDATE_JSON_BYTES)?;
        let update = update_from_wire(&key, update)?;
        let outcome = self.lock()?.apply(&key, update)?;
        Ok(outcome.into())
    }

    /// The rows changed after `from_revision` (a full patch when that revision cannot be continued); `None` when
    /// nothing changed. Acknowledges `from_revision`: one drainer per scope.
    pub fn drain_patch(
        &self,
        scope: FfiBoardScope,
        from_revision: u64,
    ) -> Result<Option<FfiBoardPatch>, FfiBoardRejection> {
        let key = BoardScopeKey::from(scope);
        let mut projector = self.lock()?;
        if !projector.is_attached(&key) {
            return Err(FfiBoardRejection::ScopeNotAttached);
        }
        Ok(projector.drain(&key, from_revision).map(Into::into))
    }

    /// Moves the read marker forward to `seq`; the "new" divider stays. `true` when it moved.
    pub fn mark_read(&self, scope: FfiBoardScope, seq: u64) -> Result<bool, FfiBoardRejection> {
        let key = BoardScopeKey::from(scope);
        Ok(self.lock()?.mark_read_up_to(&key, seq)?)
    }

    /// Drops a scope and everything it holds. `true` when it was attached.
    pub fn remove_scope(&self, scope: FfiBoardScope) -> Result<bool, FfiBoardRejection> {
        let key = BoardScopeKey::from(scope);
        Ok(self.lock()?.remove_scope(&key))
    }

    /// The scope's current revision, `None` when not attached.
    pub fn revision(&self, scope: FfiBoardScope) -> Result<Option<u64>, FfiBoardRejection> {
        let key = BoardScopeKey::from(scope);
        Ok(self.lock()?.revision(&key))
    }

    pub fn scope_count(&self) -> Result<u32, FfiBoardRejection> {
        Ok(self.lock()?.scope_count() as u32)
    }
}
